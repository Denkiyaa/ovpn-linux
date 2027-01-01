//! Arayüz, tepsi ve bağlantıyı birbirine bağlayan denetleyici.
//!
//! Bütün durum arayüz iş parçacığında durur. Diğer iş parçacıkları (openvpn
//! soketi, tepsi, dosya seçici) yalnızca [`on_app`] ile buraya iş gönderir.

use std::cell::{Cell, OnceCell, RefCell};
use std::fs;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use ksni::blocking::Handle;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{ComponentHandle, LogicalSize, Model as _, SharedString, Timer, TimerMode, VecModel};

use crate::format;
use crate::i18n::{Lang, Text, text};
use crate::link::{HISTORY, Link, Phase, STEPS};
use crate::mgmt::Msg;
use crate::profile::{self, Profile};
use crate::session::{self, Event, Foreign, Session};
use crate::tray::{self, Action, Tray};
use crate::ui::{self, AppWindow, Dialog, ProfileItem, StatItem, StepItem, Strings};
use crate::{editor, instance, paths};

/// Pencerenin iki görünümdeki boyutu (genişlik, yükseklik)
const TALL: (f32, f32) = (380.0, 640.0);
const WIDE: (f32, f32) = (800.0, 560.0);
/// Günlük sekmesinde gösterilen en fazla satır
const SHOWN_LOG: usize = 400;

thread_local! {
    static APP: OnceCell<Rc<App>> = const { OnceCell::new() };
}

/// İşi arayüz iş parçacığında çalıştırır.
fn on_app(f: impl FnOnce(&Rc<App>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || APP.with(|a| a.get().map(f).unwrap_or(())));
}

/// Açık pencerenin onaylanınca ne yapacağı.
enum Pending {
    Delete(PathBuf),
    CloseForeign { then: PathBuf, tunnels: Vec<Foreign> },
    Login { realm: String, username: bool },
}

#[derive(Default)]
struct Model {
    profiles: Vec<Profile>,
    selected: Option<PathBuf>,
    /// Son bağlantının durumu ve ait olduğu profil
    link: Link,
    link_profile: Option<Profile>,
    session: Option<Session>,
    /// Eski oturumlardan geç gelen olayları ayırt eder
    generation: u64,
    /// Şu anki bağlantı kapanınca bağlanılacak profil
    next: Option<PathBuf>,
    pending: Option<Pending>,
    notice: Option<Text>,
    /// Açılışta bulunan bağlantı "yeni bağlandı" diye duyurulmasın
    quiet: bool,
    quitting: bool,
}

impl Model {
    fn profile(&self, path: &Path) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.path == path)
    }

    fn selected(&self) -> Option<&Profile> {
        self.profile(self.selected.as_deref()?)
    }

    /// Çalışan bağlantının profili
    fn live(&self) -> Option<&Profile> {
        self.link_profile.as_ref().filter(|_| self.link.phase.is_active())
    }

    fn describes(&self, path: Option<&Path>) -> bool {
        self.link_profile.as_ref().is_some_and(|p| Some(p.path.as_path()) == path)
    }
}

pub struct App {
    ui: AppWindow,
    tray: Option<Handle<Tray>>,
    model: RefCell<Model>,
    lang: Cell<Lang>,
    profile_rows: Rc<VecModel<ProfileItem>>,
    step_rows: Rc<VecModel<StepItem>>,
    stat_rows: Rc<VecModel<StatItem>>,
    refresh_queued: Cell<bool>,
    chart_revision: Cell<i32>,
    last_tray: RefCell<tray::View>,
    ticker: Timer,
    /// Son tepsi tıklamasının etkinleştirme jetonu
    activation: RefCell<Option<String>>,
}

pub fn run(listener: UnixListener, hidden: bool, lang: Lang) -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let _ = slint::set_xdg_app_id("ovpn-tray");
    let tray = tray::spawn(lang, |action, token| on_app(move |app| app.tray_action(action, token)));
    let app = Rc::new(App {
        ui,
        tray,
        model: RefCell::default(),
        lang: Cell::new(lang),
        profile_rows: Rc::default(),
        step_rows: Rc::default(),
        stat_rows: Rc::default(),
        refresh_queued: Cell::new(false),
        chart_revision: Cell::new(0),
        last_tray: RefCell::default(),
        ticker: Timer::default(),
        activation: RefCell::default(),
    });
    app.ui.global::<Strings>().set_language(lang.index());
    app.ui.set_auto_connect(paths::auto_connect_file().exists());
    app.wire();
    APP.with(|a| a.set(app.clone()).ok());

    app.model.borrow_mut().selected = fs::read_to_string(paths::last_profile_file()).ok().map(PathBuf::from);
    app.reload_profiles();
    app.attach();
    if paths::wide_view_file().exists() {
        app.resize(WIDE);
    }
    app.refresh();

    instance::serve(listener, || on_app(|app| app.show()));
    // Tepsi yoksa gizli başlamak uygulamayı ulaşılamaz yapardı
    if !hidden || app.tray.is_none() {
        app.show();
    }
    if app.ui.get_auto_connect() {
        app.connect_on_launch();
    }
    slint::run_event_loop_until_quit()
}

impl App {
    fn wire(self: &Rc<Self>) {
        let ui = &self.ui;
        ui.set_profiles(self.profile_rows.clone().into());
        ui.set_steps(self.step_rows.clone().into());
        ui.set_stats(self.stat_rows.clone().into());
        macro_rules! on {
            ($event:ident, |$app:ident $(, $arg:ident)*| $body:expr) => {{
                let weak = Rc::downgrade(self);
                ui.$event(move |$($arg),*| {
                    if let Some($app) = weak.upgrade() { $body }
                });
            }};
        }
        on!(on_select, |app, index| app.select(index));
        on!(on_add_profile, |app| app.pick_files());
        on!(on_edit_profile, |app| app.edit());
        on!(on_delete_profile, |app| app.ask_delete());
        on!(on_main_clicked, |app| app.main_action());
        on!(on_toggle_view, |app| app.toggle_view());
        on!(on_select_language, |app, index| app.set_language(index));
        on!(on_toggle_auto_connect, |app| app.toggle_auto_connect());
        on!(on_login, |app, user, password| app.login(&user, &password));
        on!(on_dialog_accepted, |app| app.accept_dialog());
        on!(on_dialog_cancelled, |app| app.cancel_dialog());

        let weak = Rc::downgrade(self);
        ui.on_chart_path(move |w, h, series, area, _revision| {
            let Some(app) = weak.upgrade() else { return SharedString::new() };
            let model = app.model.borrow();
            chart_path(&model.link, w, h, series, area).into()
        });

        let weak = Rc::downgrade(self);
        ui.window().on_close_requested(move || {
            if let Some(app) = weak.upgrade()
                && app.tray.is_none()
            {
                app.quit();
            }
            slint::CloseRequestResponse::HideWindow
        });

        // Düzenleyiciden dönülünce profildeki değişiklikler görünsün
        ui.window().on_winit_window_event(|_, event| {
            if let WindowEvent::Focused(true) = event {
                on_app(|app| {
                    app.reload_profiles();
                    app.refresh();
                });
            }
            EventResult::Propagate
        });

        // Bağlıyken süreyi ilerletir
        let weak = Rc::downgrade(self);
        self.ticker.start(TimerMode::Repeated, Duration::from_secs(1), move || {
            if let Some(app) = weak.upgrade()
                && app.ui.window().is_visible()
                && app.model.borrow().link.phase == Phase::Connected
            {
                app.refresh();
            }
        });
    }

    // --- pencere ve tepsi ---

    fn show(&self) {
        // Wayland'da açık bir pencere kendini öne alamaz; yeniden açmak alır
        if self.ui.window().is_visible() {
            let _ = self.ui.hide();
        }
        if let Some(token) = self.activation.take() {
            // SAFETY: Ortamı yalnızca Rust kodu okuyor, o da std'nin kilidinden geçiyor.
            // Pencere açılırken winit jetonu okuyup değişkeni siliyor.
            unsafe { std::env::set_var("XDG_ACTIVATION_TOKEN", token) };
        }
        if let Err(e) = self.ui.show() {
            eprintln!("ovpn-tray: {}: {e}", self.lang.get().pick("pencere açılamadı", "could not open the window"));
        }
        self.refresh();
    }

    /// Pencere açık ve kullanıcının önünde mi? Arkada kalmışsa ya da küçültülmüşse değil.
    fn in_front(&self) -> bool {
        self.ui.window().is_visible() && self.ui.window().with_winit_window(|w| w.has_focus()).unwrap_or(false)
    }

    fn resize(&self, (width, height): (f32, f32)) {
        self.ui.window().set_size(LogicalSize::new(width, height));
    }

    /// Dikey ve geniş görünüm arasında geçer, seçimi hatırlar.
    fn toggle_view(&self) {
        let file = paths::wide_view_file();
        self.ui.window().set_maximized(false);
        if self.ui.get_wide() {
            let _ = fs::remove_file(&file);
            self.resize(TALL);
        } else {
            if let Some(dir) = file.parent() {
                let _ = fs::create_dir_all(dir);
            }
            let _ = fs::write(&file, "");
            self.resize(WIDE);
        }
    }

    fn toggle_auto_connect(&self) {
        let file = paths::auto_connect_file();
        let result = if self.ui.get_auto_connect() {
            fs::remove_file(&file)
        } else {
            file.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| fs::write(&file, ""))
        };
        if let Err(e) = result {
            self.model.borrow_mut().notice = Some(text!("Ayar kaydedilemedi: {e}", "Could not save the setting: {e}"));
            self.refresh();
        }
        self.ui.set_auto_connect(file.exists());
    }

    /// Dili hemen değiştirir ve sonraki açılış için saklar.
    fn set_language(&self, index: i32) {
        let Some(lang) = Lang::ALL.into_iter().find(|l| l.index() == index) else { return };
        self.lang.set(lang);
        self.ui.global::<Strings>().set_language(index);
        if let Err(e) = lang.save() {
            self.model.borrow_mut().notice =
                Some(text!("Dil seçimi kaydedilemedi: {e}", "Could not save the language choice: {e}"));
        }
        self.refresh();
    }

    fn tray_action(self: &Rc<Self>, action: Action, token: Option<String>) {
        self.activation.replace(token);
        match action {
            Action::ToggleWindow if self.in_front() => {
                let _ = self.ui.hide();
            }
            Action::ToggleWindow | Action::ShowWindow => self.show(),
            Action::Connect(path) => {
                self.set_selected(path.clone());
                self.connect(path);
            }
            Action::Disconnect => self.disconnect(),
            Action::Quit => self.quit(),
        }
        self.refresh();
    }

    /// Önce tüneli kapatır, kapanınca çıkar.
    fn quit(&self) {
        let mut m = self.model.borrow_mut();
        m.next = None;
        m.quitting = true;
        match &m.session {
            Some(session) => {
                session.stop();
                Timer::single_shot(Duration::from_secs(6), || {
                    let _ = slint::quit_event_loop();
                });
            }
            None => {
                let _ = slint::quit_event_loop();
            }
        }
    }

    // --- profiller ---

    fn reload_profiles(&self) {
        let mut m = self.model.borrow_mut();
        m.profiles = profile::list(&paths::profiles_dir());
        if m.selected().is_none() {
            m.selected = m.profiles.first().map(|p| p.path.clone());
        }
    }

    fn select(&self, index: i32) {
        let path = self.model.borrow().profiles.get(index as usize).map(|p| p.path.clone());
        if let Some(path) = path {
            self.set_selected(path);
            self.refresh();
        }
    }

    fn set_selected(&self, path: PathBuf) {
        let file = paths::last_profile_file();
        if let Some(dir) = file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(&file, path.to_string_lossy().as_bytes());
        let mut m = self.model.borrow_mut();
        m.notice = None;
        m.selected = Some(path);
    }

    fn pick_files(&self) {
        let lang = self.lang.get();
        thread::spawn(move || {
            let files = rfd::FileDialog::new()
                .set_title(lang.pick("OpenVPN profili seç", "Choose an OpenVPN profile"))
                .add_filter(lang.pick("OpenVPN profili", "OpenVPN profile"), &["ovpn", "conf"])
                .add_filter(lang.pick("Tüm dosyalar", "All files"), &["*"])
                .pick_files()
                .unwrap_or_default();
            on_app(move |app| app.import(&files));
        });
    }

    fn import(&self, files: &[PathBuf]) {
        let mut notes: Vec<Text> = Vec::new();
        let mut added = None;
        for file in files {
            match profile::import(file, &paths::profiles_dir()) {
                Ok(done) => {
                    if !done.ignored.is_empty() {
                        let ignored = done.ignored.join(", ");
                        notes.push(text!(
                            "Güvenlik için profildeki şu ayarlar kullanılmayacak: {ignored}.",
                            "For security, these settings in the profile will not be used: {ignored}.",
                        ));
                    }
                    added = Some(done.path);
                }
                Err(why) => notes.push(why),
            }
        }
        if let Some(path) = added {
            self.set_selected(path);
        }
        self.reload_profiles();
        self.model.borrow_mut().notice = notes.into_iter().reduce(|a, b| Text {
            tr: a.tr + "\n" + &b.tr,
            en: a.en + "\n" + &b.en,
        });
        self.refresh();
    }

    fn edit(&self) {
        let (path, live) = {
            let m = self.model.borrow();
            let Some(p) = m.selected() else { return };
            (p.path.clone(), m.live().is_some_and(|l| l.path == p.path))
        };
        self.model.borrow_mut().notice = live.then(|| {
            text!(
                "Profilde yaptığın değişiklikler bir sonraki bağlanışta geçerli olur.",
                "Changes you make to the profile take effect the next time you connect.",
            )
        });
        self.refresh();
        thread::spawn(move || {
            if let Err(why) = editor::open(&path) {
                on_app(move |app| {
                    app.model.borrow_mut().notice = Some(why);
                    app.refresh();
                });
            }
        });
    }

    fn ask_delete(&self) {
        let Some((path, name)) = self.model.borrow().selected().map(|p| (p.path.clone(), p.name.clone())) else {
            return;
        };
        let lang = self.lang.get();
        self.open_dialog(
            Pending::Delete(path),
            lang.pick("Profil silinsin mi?", "Delete this profile?"),
            text!(
                "“{name}” bu bilgisayardan silinecek. Dosyanın başka bir kopyası yoksa geri alamazsın.",
                "“{name}” will be deleted from this computer. You can't undo this unless you have another copy of the file.",
            )
            .get(lang),
            lang.pick("Sil", "Delete"),
        );
    }

    fn delete(&self, path: &Path) {
        let result = fs::remove_file(path);
        self.reload_profiles();
        self.model.borrow_mut().notice = result.err().map(|e| text!("Profil silinemedi: {e}", "Could not delete the profile: {e}"));
        self.refresh();
    }

    // --- bağlantı ---

    fn main_action(self: &Rc<Self>) {
        let (path, stop) = {
            let m = self.model.borrow();
            let Some(p) = m.selected() else { return };
            (p.path.clone(), m.live().is_some_and(|l| l.path == p.path))
        };
        if stop { self.disconnect() } else { self.connect(path) }
        self.refresh();
    }

    fn connect(self: &Rc<Self>, path: PathBuf) {
        {
            let mut m = self.model.borrow_mut();
            m.notice = None;
            if m.session.is_some() {
                if !m.describes(Some(&path)) {
                    m.next = Some(path);
                    drop(m);
                    self.stop_session();
                }
                return;
            }
        }
        let tunnels = session::foreign_tunnels();
        if tunnels.is_empty() {
            return self.begin(&path);
        }
        let names = tunnels.iter().map(|t| format!("“{}”", t.name)).collect::<Vec<_>>().join(", ");
        let lang = self.lang.get();
        self.show();
        self.open_dialog(
            Pending::CloseForeign { then: path, tunnels },
            lang.pick("Başka bir VPN bağlantısı açık", "Another VPN connection is open"),
            text!(
                "{names} başka bir uygulamadan bağlı. İki tünel aynı anda çakışır, devam etmek için önce o kapatılacak.",
                "Connected from another app: {names}. Two tunnels at once conflict, so it will be closed before continuing.",
            )
            .get(lang),
            lang.pick("Kapat ve bağlan", "Close and connect"),
        );
    }

    /// Devralınmış bir tünel varsa ona dokunmaz.
    fn connect_on_launch(self: &Rc<Self>) {
        let path = {
            let m = self.model.borrow();
            m.selected().filter(|_| m.session.is_none()).map(|p| p.path.clone())
        };
        if let Some(path) = path {
            self.connect(path);
        }
    }

    fn begin(&self, path: &Path) {
        // Profil açılıştan beri düzenlenmiş olabilir
        self.reload_profiles();
        let mut m = self.model.borrow_mut();
        let Some(profile) = m.profile(path).cloned() else { return };
        m.generation += 1;
        m.quiet = false;
        m.link = Link::start(&profile, Instant::now());
        self.ui.set_login_user(SharedString::new());
        m.session = Some(Session::start(&profile, sink(m.generation)));
        m.link_profile = Some(profile);
        drop(m);
        self.queue_refresh();
    }

    /// Önceki çalışmadan açık kalmış tüneli devralır.
    fn attach(&self) {
        let mut m = self.model.borrow_mut();
        let generation = m.generation + 1;
        let Some((session, path)) = Session::attach(sink(generation)) else { return };
        let profile = m.profile(&path).cloned().unwrap_or_else(|| Profile::parse(&path, ""));
        m.generation = generation;
        m.quiet = true;
        m.link = Link::start(&profile, Instant::now());
        m.selected = Some(path);
        m.session = Some(session);
        m.link_profile = Some(profile);
    }

    fn disconnect(&self) {
        self.model.borrow_mut().next = None;
        self.stop_session();
    }

    fn stop_session(&self) {
        let mut m = self.model.borrow_mut();
        if let Some(session) = &m.session {
            session.stop();
            m.link.phase = Phase::Disconnecting;
        }
        if matches!(m.pending, Some(Pending::Login { .. })) {
            drop(m);
            self.close_dialog();
        }
    }

    fn on_event(self: &Rc<Self>, generation: u64, event: Event) {
        let mut m = self.model.borrow_mut();
        if generation != m.generation {
            return;
        }
        let before = m.link.phase;
        let mut next = None;
        match event {
            Event::Msg(msg) => {
                let Model { link, link_profile, .. } = &mut *m;
                if let Some(profile) = link_profile {
                    link.apply(&msg, profile, Instant::now());
                }
                if let Msg::NeedPassword { realm, username, challenge } = msg {
                    drop(m);
                    self.ask_password(realm, username, challenge);
                    return self.queue_refresh();
                }
            }
            Event::LaunchFailed(why) => {
                m.session = None;
                if before == Phase::Disconnecting { m.link.ended() } else { m.link.fail(why) }
                next = m.next.take();
            }
            Event::Ended => {
                m.session = None;
                m.link.ended();
                next = m.next.take();
            }
        }
        let after = m.link.phase;
        if m.session.is_none() && m.quitting {
            let _ = slint::quit_event_loop();
            return;
        }
        let quiet = m.quiet;
        m.quiet &= after != Phase::Connected;
        let message = (before != after && !quiet).then(|| announcement(&m, before, self.lang.get())).flatten();
        let login_open = m.session.is_none() && matches!(m.pending, Some(Pending::Login { .. }));
        drop(m);

        if login_open {
            self.close_dialog();
        }
        if let Some(text) = message
            && !self.ui.window().is_visible()
        {
            notify(text);
        }
        if let Some(path) = next {
            self.connect(path);
        }
        self.queue_refresh();
    }

    fn ask_password(&self, realm: String, username: bool, challenge: bool) {
        if challenge {
            self.stop_session();
            self.model.borrow_mut().link.fail(text!(
                "Bu sunucu ek bir doğrulama kodu istiyor. Bu özellik henüz yok.",
                "This server asks for an extra verification code. That is not supported yet.",
            ));
            return;
        }
        let lang = self.lang.get();
        let (title, body) = {
            let m = self.model.borrow();
            let title = if realm == "Private Key" {
                lang.pick("Anahtar parolası gerekli", "Key password required")
            } else {
                lang.pick("Giriş bilgisi gerekli", "Login required")
            };
            let name = m.link_profile.as_ref().map(|p| p.name.clone()).unwrap_or_default();
            (title, m.link.problem.clone().unwrap_or_else(|| text!("“{name}” profili için.", "For the profile “{name}”.")))
        };
        self.show();
        self.open_dialog(Pending::Login { realm, username }, title, body.get(lang), lang.pick("Bağlan", "Connect"));
    }

    // --- soru pencereleri ---

    fn open_dialog(&self, pending: Pending, title: &str, body: &str, accept: &str) {
        self.close_dialog();
        let ui = &self.ui;
        ui.set_dialog_title(title.into());
        ui.set_dialog_body(body.into());
        ui.set_dialog_accept(accept.into());
        ui.set_dialog_danger(matches!(pending, Pending::Delete(_)));
        let kind = match &pending {
            Pending::Login { username, .. } => {
                ui.set_login_username(*username);
                Dialog::Login
            }
            _ => Dialog::Confirm,
        };
        self.model.borrow_mut().pending = Some(pending);
        ui.set_dialog(kind);
    }

    fn close_dialog(&self) {
        self.model.borrow_mut().pending = None;
        self.ui.set_dialog(Dialog::None);
    }

    fn login(&self, user: &str, password: &str) {
        let m = self.model.borrow();
        if let (Some(Pending::Login { realm, username }), Some(session)) = (&m.pending, &m.session) {
            session.answer(realm, username.then_some(user), password);
        }
        drop(m);
        self.model.borrow_mut().link.problem = None;
        self.close_dialog();
        self.refresh();
    }

    fn accept_dialog(self: &Rc<Self>) {
        let pending = self.model.borrow_mut().pending.take();
        self.close_dialog();
        match pending {
            Some(Pending::Delete(path)) => self.delete(&path),
            Some(Pending::CloseForeign { then, tunnels }) => {
                thread::spawn(move || {
                    let result = session::close_foreign(&tunnels);
                    on_app(move |app| {
                        match result {
                            Ok(()) => app.begin(&then),
                            Err(why) => app.model.borrow_mut().notice = Some(why),
                        }
                        app.refresh();
                    });
                });
            }
            Some(Pending::Login { .. }) | None => {}
        }
    }

    fn cancel_dialog(&self) {
        let login = matches!(self.model.borrow().pending, Some(Pending::Login { .. }));
        self.close_dialog();
        if login {
            self.disconnect();
        }
        self.refresh();
    }

    // --- ekrana yansıtma ---

    /// Art arda gelen olayları tek çizimde toplar.
    fn queue_refresh(&self) {
        if !self.refresh_queued.replace(true) {
            Timer::single_shot(Duration::from_millis(30), || {
                APP.with(|a| a.get().map(|app| app.refresh()).unwrap_or(()));
            });
        }
    }

    fn refresh(&self) {
        self.refresh_queued.set(false);
        let lang = self.lang.get();
        let shown = |t: Option<&Text>| SharedString::from(t.map_or("", |t| t.get(lang)));
        let m = self.model.borrow();
        self.refresh_tray(&m);
        if !self.ui.window().is_visible() {
            return;
        }
        let ui = &self.ui;
        let live = m.live().map(|p| p.path.as_path());
        let items: Vec<_> = m
            .profiles
            .iter()
            .map(|p| ProfileItem {
                name: p.name.as_str().into(),
                detail: p.summary(lang).into(),
                live: live == Some(p.path.as_path()),
            })
            .collect();
        sync(&self.profile_rows, items);
        let selected = m.profiles.iter().position(|p| Some(&p.path) == m.selected.as_ref());
        ui.set_selected(selected.map_or(-1, |i| i as i32));
        ui.set_live_phase(m.link.phase.into());
        let Some(profile) = m.selected() else {
            ui.set_problem(shown(m.notice.as_ref()));
            return;
        };

        let own = m.describes(Some(&profile.path));
        let idle = Link::default();
        let link = if own { &m.link } else { &idle };
        ui.set_phase(link.phase.into());
        ui.set_headline(headline(link, lang).into());
        ui.set_profile_name(profile.name.as_str().into());
        ui.set_live_elsewhere(m.live().filter(|_| !own).map(|p| p.name.as_str().into()).unwrap_or_default());
        ui.set_problem(shown(link.problem.as_ref().or(m.notice.as_ref())));
        ui.set_main_action(
            match link.phase {
                Phase::Idle if m.live().is_some() => lang.pick("Bu profile geç", "Switch to this profile"),
                Phase::Idle => lang.pick("Bağlan", "Connect"),
                Phase::Connecting => lang.pick("Vazgeç", "Cancel"),
                Phase::Connected | Phase::Reconnecting => lang.pick("Bağlantıyı kes", "Disconnect"),
                Phase::Disconnecting => lang.pick("Kapatılıyor…", "Disconnecting…"),
                Phase::Failed => lang.pick("Yeniden dene", "Try again"),
            }
            .into(),
        );
        ui.set_main_enabled(link.phase != Phase::Disconnecting && m.next.is_none());
        sync(&self.step_rows, steps(link, lang));
        sync(&self.stat_rows, stats(link, profile, lang));

        let (down, up) = link.rate();
        ui.set_down_rate(format::rate(down, lang).into());
        ui.set_up_rate(format::rate(up, lang).into());
        ui.set_peak(format!("{} {}", lang.pick("En yüksek", "Peak"), format::rate(peak(link), lang)).into());
        self.chart_revision.set(self.chart_revision.get().wrapping_add(1));
        ui.set_chart_revision(self.chart_revision.get());

        let skip = link.log.len().saturating_sub(SHOWN_LOG);
        let log: Vec<_> =
            link.log.iter().skip(skip).map(|l| format!("{}  {}", format::clock(l.time), l.text)).collect();
        ui.set_log_text(log.join("\n").into());
    }

    fn refresh_tray(&self, m: &Model) {
        let Some(handle) = &self.tray else { return };
        let lang = self.lang.get();
        let status = match m.link_profile.as_ref().filter(|_| m.link.phase != Phase::Idle) {
            Some(p) => format!("{}: {}", p.name, headline(&m.link, lang)),
            None => lang.pick("Bağlı değil", "Not connected").into(),
        };
        let view = tray::View {
            lang,
            phase: m.link.phase,
            status,
            active: m.live().map(|p| p.path.clone()),
            profiles: m.profiles.iter().map(|p| (p.path.clone(), p.name.clone())).collect(),
        };
        if *self.last_tray.borrow() != view {
            tray::update(handle, view.clone());
            *self.last_tray.borrow_mut() = view;
        }
    }
}

fn sink(generation: u64) -> impl Fn(Event) + Send + 'static {
    move |event| on_app(move |app| app.on_event(generation, event))
}

/// Satırları yerinde günceller. Listeyi baştan kurmak satırları da yeniden
/// yaratır ve o sırada basılı olan tıklama kaybolurdu.
fn sync<T: Clone + PartialEq + 'static>(rows: &VecModel<T>, items: Vec<T>) {
    while rows.row_count() > items.len() {
        rows.remove(rows.row_count() - 1);
    }
    for (i, item) in items.into_iter().enumerate() {
        match rows.row_data(i) {
            Some(old) if old == item => {}
            Some(_) => rows.set_row_data(i, item),
            None => rows.push(item),
        }
    }
}

fn headline(link: &Link, lang: Lang) -> &'static str {
    match link.phase {
        Phase::Idle => lang.pick("Bağlı değil", "Not connected"),
        Phase::Connecting => lang.pick("Bağlanıyor", "Connecting"),
        Phase::Connected => lang.pick("Bağlı", "Connected"),
        Phase::Reconnecting => lang.pick("Yeniden bağlanıyor", "Reconnecting"),
        Phase::Disconnecting => lang.pick("Kapatılıyor", "Disconnecting"),
        Phase::Failed if link.since.is_some() => lang.pick("Bağlantı koptu", "Connection lost"),
        Phase::Failed => lang.pick("Bağlanamadı", "Couldn't connect"),
    }
}

fn steps(link: &Link, lang: Lang) -> Vec<StepItem> {
    STEPS
        .iter()
        .enumerate()
        .map(|(i, &(tr, en))| StepItem {
            title: lang.pick(tr, en).into(),
            time: link.step_secs[i].filter(|_| i < link.step).map(|s| format::step_time(s, lang)).unwrap_or_default().into(),
            done: i < link.step,
            active: i == link.step,
        })
        .collect()
}

fn stats(link: &Link, profile: &Profile, lang: Lang) -> Vec<StatItem> {
    let item = |label: &str, value: String| StatItem {
        label: label.into(),
        value: if value.is_empty() { "–".into() } else { value.into() },
    };
    let limited = |routes: usize| match routes {
        0 => lang.pick("Yalnızca VPN ağı", "VPN network only").to_owned(),
        1 => lang.pick("1 adres aralığı", "1 address range").to_owned(),
        n => format!("{n} {}", lang.pick("adres aralığı", "address ranges")),
    };
    let all_traffic = || lang.pick("Tüm trafik", "All traffic").to_owned();
    if link.phase != Phase::Connected {
        return vec![
            item(lang.pick("Sunucu", "Server"), profile.remote.host.clone()),
            item(lang.pick("Bağlantı", "Connection"), format!("{}, port {}", profile.remote.proto, profile.remote.port)),
            item(
                lang.pick("Tünelden geçen", "Through the tunnel"),
                if profile.redirect_gateway {
                    all_traffic()
                } else if profile.is_split() {
                    limited(profile.routes)
                } else {
                    lang.pick("Sunucu belirler", "Set by the server").into()
                },
            ),
        ];
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    vec![
        item(lang.pick("Süre", "Duration"), link.since.map(|s| format::duration(now.saturating_sub(s), lang)).unwrap_or_default()),
        item(lang.pick("VPN adresin", "Your VPN address"), link.local_ip.clone()),
        item(lang.pick("Sunucu", "Server"), link.server.clone()),
        item(lang.pick("Tünelden geçen", "Through the tunnel"), if link.all_traffic { all_traffic() } else { limited(link.routes) }),
        item(lang.pick("İndirilen", "Downloaded"), format::bytes(link.rx, lang)),
        item(lang.pick("Yüklenen", "Uploaded"), format::bytes(link.tx, lang)),
    ]
}

fn peak(link: &Link) -> f64 {
    link.history.iter().map(|(d, u)| d.max(*u)).fold(0.0, f64::max)
}

/// Son bir dakikanın grafiği, sağdan sola akan yumuşak bir çizgi olarak.
fn chart_path(link: &Link, w: f32, h: f32, series: i32, area: bool) -> String {
    if link.history.len() < 2 || w <= 0.0 || h <= 0.0 {
        return String::new();
    }
    // Boştaki birkaç baytlık trafik dağ gibi görünmesin
    let top = peak(link).max(8.0 * 1024.0) as f32;
    let dx = w / (HISTORY - 1) as f32;
    let first = w - dx * (link.history.len() - 1) as f32;
    let point = |i: usize, (d, u): &(f64, f64)| {
        let v = if series == 0 { *d } else { *u } as f32;
        (first + dx * i as f32, h - 2.0 - v / top * (h - 8.0))
    };
    let mut points = link.history.iter().enumerate().map(|(i, s)| point(i, s));
    let (mut x, mut y) = points.next().unwrap_or_default();
    let mut path = format!("M {x:.1} {y:.1}");
    for (nx, ny) in points {
        let mid = (x + nx) / 2.0;
        path += &format!(" C {mid:.1} {y:.1} {mid:.1} {ny:.1} {nx:.1} {ny:.1}");
        (x, y) = (nx, ny);
    }
    if area {
        path += &format!(" L {w:.1} {h:.1} L {first:.1} {h:.1} Z");
    }
    path
}

/// Pencere kapalıyken gösterilecek bildirim.
fn announcement(m: &Model, before: Phase, lang: Lang) -> Option<(String, String)> {
    let name = m.link_profile.as_ref()?.name.clone();
    Some(match m.link.phase {
        Phase::Connected => (lang.pick(format!("{name} bağlandı"), format!("{name} connected")), m.link.local_ip.clone()),
        Phase::Reconnecting if before == Phase::Connected => {
            let title = lang.pick(format!("{name} bağlantısı koptu"), format!("{name} disconnected"));
            (title, lang.pick("Yeniden bağlanılıyor.", "Reconnecting.").into())
        }
        Phase::Failed => {
            let why = m.link.problem.as_ref().map(|t| t.get(lang).to_owned()).unwrap_or_default();
            (format!("{name}: {}", headline(&m.link, lang).to_lowercase()), why)
        }
        _ => return None,
    })
}

fn notify((title, body): (String, String)) {
    thread::spawn(move || {
        let _ = notify_rust::Notification::new()
            .appname("OVPN Tray")
            .icon("ovpn-tray")
            .hint(notify_rust::Hint::DesktopEntry("ovpn-tray".into()))
            .summary(&title)
            .body(&body)
            .show();
    });
}

impl From<Phase> for ui::Phase {
    fn from(p: Phase) -> Self {
        match p {
            Phase::Idle => ui::Phase::Idle,
            Phase::Connecting => ui::Phase::Connecting,
            Phase::Connected => ui::Phase::Connected,
            Phase::Reconnecting => ui::Phase::Reconnecting,
            Phase::Disconnecting => ui::Phase::Disconnecting,
            Phase::Failed => ui::Phase::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_touches_only_what_changed() {
        let rows = VecModel::from(vec![1, 2, 3]);
        for want in [vec![1, 5, 3], vec![1], vec![], vec![4, 6]] {
            sync(&rows, want.clone());
            assert_eq!(rows.iter().collect::<Vec<_>>(), want);
        }
    }

    #[test]
    fn chart_stays_inside_its_box() {
        let mut link = Link::default();
        assert_eq!(chart_path(&link, 100.0, 50.0, 0, false), "");
        link.history = (0..HISTORY).map(|i| (i as f64 * 1e6, 10.0)).collect();
        for series in [0, 1] {
            let path = chart_path(&link, 590.0, 200.0, series, true);
            assert!(path.starts_with("M 0.0 ") && path.ends_with(" Z"));
            let numbers: Vec<f32> = path.split(' ').filter_map(|t| t.parse().ok()).collect();
            assert!(numbers.chunks(2).all(|p| (0.0..=590.1).contains(&p[0]) && (0.0..=200.0).contains(&p[1])));
        }
    }
}
