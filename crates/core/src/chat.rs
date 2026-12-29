//! Some chat clients flash instead of sending a Windows notification.
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Client {
    WeCom,
    WeChat,
}

impl Client {
    pub fn from_exe(path: &str) -> Option<Self> {
        let name = path.rsplit(['\\', '/']).next()?;
        if name.eq_ignore_ascii_case("WXWork.exe") {
            Some(Self::WeCom)
        } else if name.eq_ignore_ascii_case("Weixin.exe") || name.eq_ignore_ascii_case("WeChat.exe") {
            Some(Self::WeChat)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::WeCom => crate::i18n::tr("WeCom"),
            Self::WeChat => crate::i18n::tr("WeChat"),
        }
    }
}

/// Identify the process that flashed, even when its main window disappears into the tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin {
    pub client: Client,
    pub pid: u32,
    pub hwnd: isize,
    pub uid: Option<u32>,
}

/// Clicking a reminder can only switch to a live window or operate an existing tray icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Window(isize),
    Tray(usize),
}

impl Origin {
    /// The tray can reorder between the flash and the click. Resolve its index only now.
    pub fn target(&self, windows: impl Iterator<Item = (isize, u32)>, icons: impl Iterator<Item = (usize, isize, u32, u32)>) -> Option<Target> {
        if self.pid == 0 {
            return None;
        }
        let mut window = None;
        for (h, _) in windows.filter(|&(_, pid)| pid == self.pid) {
            if self.uid.is_none() && h == self.hwnd {
                return Some(Target::Window(h));
            }
            window.get_or_insert(Target::Window(h));
        }
        let mut tray = None;
        for (index, h, uid, _) in icons.filter(|&(_, _, _, pid)| pid == self.pid) {
            if h == self.hwnd && Some(uid) == self.uid {
                return Some(Target::Tray(index));
            }
            tray.get_or_insert(Target::Tray(index));
        }
        window.or(tray)
    }
}

/// Only one toast fits in the pill. Keep at most one reminder per client while it is occupied.
#[derive(Default)]
pub struct Reminders {
    flashes: HashMap<Client, Flashes>,
    waiting: VecDeque<Origin>,
}

impl Reminders {
    pub fn flashes(&mut self, client: Client) -> &mut Flashes {
        self.flashes.entry(client).or_default()
    }

    pub fn queue(&mut self, source: Origin) {
        self.clear(source.client);
        self.waiting.push_back(source);
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    pub fn clear(&mut self, client: Client) {
        self.waiting.retain(|s| s.client != client);
    }

    pub fn pop(&mut self) -> Option<Origin> {
        self.waiting.pop_front()
    }
}

#[derive(Default)]
pub struct Flashes {
    last: Option<Instant>,
    // An icon can alternate between two pictures instead of going blank.
    previous: Option<(isize, u32, Vec<u8>, Instant)>,
}

impl Flashes {
    /// Only changes to an existing icon are passed in. Ignore a single icon or status change.
    pub fn blink(&mut self, hwnd: isize, uid: u32, before: &[u8], after: &[u8], now: Instant) -> bool {
        if before == after {
            return false;
        }
        let blank = |pixels: &[u8]| pixels.chunks_exact(4).all(|p| p[3] == 0);
        let previous = self.previous.replace((hwnd, uid, before.to_vec(), now));
        !blank(before) && (blank(after) || previous.is_some_and(|(h, id, image, at)| h == hwnd && id == uid && image == after && now.duration_since(at) <= Duration::from_millis(1500)))
    }

    /// Window and tray flashes often arrive together and can continue until the chat is opened.
    /// Measure from the last pulse, so dismissing a reminder silences the rest of that burst.
    pub fn starts_burst(&mut self, now: Instant) -> bool {
        self.last.replace(now).is_none_or(|last| now.duration_since(last) >= Duration::from_secs(3))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_client_but_not_helpers_or_other_messengers() {
        assert_eq!(Client::from_exe(r"C:\Program Files (x86)\WXWork\wxwork.EXE"), Some(Client::WeCom));
        assert_eq!(Client::from_exe(r"C:\Apps\Weixin\Weixin.exe"), Some(Client::WeChat));
        assert_eq!(Client::from_exe("WeChat.exe"), Some(Client::WeChat));
        for exe in ["QQ.exe", "WeixinAppEx.exe", "WeChatAppEx.exe", "WXWorkWeb.exe", "NotWXWork.exe", "WXWork.exe.old"] {
            assert_eq!(Client::from_exe(exe), None);
        }
    }

    #[test]
    fn a_blank_or_alternating_tray_icon_blinks_but_a_status_change_does_not() {
        let mut f = Flashes::default();
        let t = Instant::now();
        let (a, b, clear) = (&[1, 2, 3, 255], &[4, 5, 6, 255], &[0, 0, 0, 0]);
        assert!(!f.blink(9, 1, a, a, t));
        assert!(f.blink(9, 1, a, clear, t));
        assert!(!f.blink(9, 1, clear, a, t));
        assert!(!f.blink(9, 1, a, b, t));
        assert!(f.blink(9, 1, b, a, t + Duration::from_millis(500)));
        assert!(!f.blink(9, 1, a, b, t + Duration::from_secs(4)));
        assert!(!f.blink(9, 2, b, a, t + Duration::from_secs(5)));
    }

    fn origin(client: Client) -> Origin {
        Origin { client, pid: 12, hwnd: 27, uid: None }
    }

    #[test]
    fn a_chat_hidden_to_the_tray_reuses_its_icon_even_after_reordering() {
        let src = Origin { uid: Some(3), ..origin(Client::WeChat) };
        let icons = [(0, 50, 3, 99), (1, 27, 2, 12), (2, 27, 3, 12)];
        assert_eq!(src.target([].into_iter(), icons.into_iter()), Some(Target::Tray(2)));
        assert_eq!(src.target([(31, 12)].into_iter(), icons.into_iter()), Some(Target::Tray(2)));
    }

    #[test]
    fn a_window_can_be_minimized_or_retire_to_the_tray_before_the_click() {
        let src = origin(Client::WeCom);
        let icons = [(3, 65, 1, 12)];
        assert_eq!(src.target([(17, 12), (27, 12)].into_iter(), icons.into_iter()), Some(Target::Window(27)));
        assert_eq!(src.target([].into_iter(), icons.into_iter()), Some(Target::Tray(3)));
    }

    #[test]
    fn an_exited_client_or_reused_handle_never_opens_another_instance() {
        let src = origin(Client::WeChat);
        assert_eq!(src.target([].into_iter(), [].into_iter()), None);
        assert_eq!(src.target([(27, 55)].into_iter(), [(0, 27, 1, 55)].into_iter()), None);
    }

    #[test]
    fn simultaneous_flashes_are_independent_and_real_notifications_take_precedence() {
        use Client::*;
        let mut r = Reminders::default();
        let t = Instant::now();
        for c in [WeChat, WeCom] {
            assert!(r.flashes(c).starts_burst(t));
            r.queue(origin(c));
            assert!(!r.flashes(c).starts_burst(t));
        }
        assert_eq!(r.pop(), Some(origin(WeChat)));
        assert_eq!(r.pop(), Some(origin(WeCom)));
        let latest = Origin { pid: 42, ..origin(WeChat) };
        r.queue(origin(WeChat));
        r.queue(latest);
        r.queue(origin(WeCom));
        r.clear(WeCom);
        assert_eq!(r.pop(), Some(latest));
        assert_eq!(r.pop(), None);
    }

    #[test]
    fn one_reminder_per_burst_even_if_it_outlasts_the_toast() {
        let mut f = Flashes::default();
        let t = Instant::now();
        assert!(f.starts_burst(t));
        for i in 0..20 {
            assert!(!f.starts_burst(t + Duration::from_millis(i * 500)));
        }
        assert!(f.starts_burst(t + Duration::from_secs(13)));
    }
}
