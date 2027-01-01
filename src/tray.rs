//! Sistem tepsisi simgesi (StatusNotifierItem).

use std::path::PathBuf;

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{MenuItem, StandardItem};
use resvg::{tiny_skia, usvg};

use crate::i18n::Lang;
use crate::link::Phase;

#[derive(Debug, Clone)]
pub enum Action {
    ToggleWindow,
    ShowWindow,
    Connect(PathBuf),
    Disconnect,
    Quit,
}

#[derive(Default, Clone, PartialEq)]
pub struct View {
    pub lang: Lang,
    pub phase: Phase,
    pub status: String,
    /// Bağlı ya da bağlanan profil
    pub active: Option<PathBuf>,
    pub profiles: Vec<(PathBuf, String)>,
}

pub struct Tray {
    view: View,
    act: Box<Act>,
}

/// İkinci değer, tıklamayla gelen Wayland etkinleştirme jetonu: pencerenin öne gelmesine izin verir.
type Act = dyn Fn(Action, Option<String>) + Send;

pub fn spawn(lang: Lang, act: impl Fn(Action, Option<String>) + Send + 'static) -> Option<Handle<Tray>> {
    Tray { view: View { lang, ..Default::default() }, act: Box::new(act) }
        .spawn()
        .inspect_err(|e| {
            let what = lang.pick("sistem tepsisi kullanılamıyor", "the system tray is unavailable");
            eprintln!("ovpn-tray: {what}: {e}");
        })
        .ok()
}

pub fn update(handle: &Handle<Tray>, view: View) {
    handle.update(|t| t.view = view);
}

pub fn color(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "#66727f",
        Phase::Connected => "#2f9e6e",
        Phase::Connecting | Phase::Reconnecting | Phase::Disconnecting => "#dd7a16",
        Phase::Failed => "#cf4a40",
    }
}

/// Kalkanın içindeki işaret. Durum yalnızca renkten anlaşılmasın diye her durumda değişir.
fn glyph(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => include_str!("../assets/tray/idle.svg"),
        Phase::Connected => include_str!("../assets/tray/connected.svg"),
        Phase::Connecting | Phase::Reconnecting | Phase::Disconnecting => include_str!("../assets/tray/busy.svg"),
        Phase::Failed => include_str!("../assets/tray/failed.svg"),
    }
}

/// Kalkan simgesi, durumun renginde.
fn icon(phase: Phase, size: u32) -> Option<ksni::Icon> {
    let svg = glyph(phase).replace("#STATE", color(phase));
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let scale = size as f32 / tree.size().width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let data = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.alpha(), c.red(), c.green(), c.blue()]
        })
        .collect();
    Some(ksni::Icon { width: size as i32, height: size as i32, data })
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "ovpn-tray".into()
    }
    fn title(&self) -> String {
        "OVPN Tray".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [22, 32, 48].into_iter().filter_map(|s| icon(self.view.phase, s)).collect()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: "OVPN Tray".into(), description: self.view.status.clone(), ..Default::default() }
    }
    fn activate(&mut self, _x: i32, _y: i32, token: Option<String>) {
        (self.act)(Action::ToggleWindow, token);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let lang = self.view.lang;
        let item = |label: String, action: Action| -> MenuItem<Self> {
            StandardItem {
                // tek "_" menülerde kısayol harfi sayılır ve görünmez
                label: label.replace('_', "__"),
                activate: Box::new(move |t: &mut Self, token| (t.act)(action.clone(), token)),
                ..Default::default()
            }
            .into()
        };
        let mut menu = vec![
            StandardItem { label: self.view.status.replace('_', "__"), enabled: false, ..Default::default() }.into(),
            MenuItem::Separator,
        ];
        for (path, name) in &self.view.profiles {
            menu.push(if self.view.active.as_ref() == Some(path) {
                item(format!("{}: {name}", lang.pick("Bağlantıyı kes", "Disconnect")), Action::Disconnect)
            } else {
                item(format!("{}: {name}", lang.pick("Bağlan", "Connect")), Action::Connect(path.clone()))
            });
        }
        if !self.view.profiles.is_empty() {
            menu.push(MenuItem::Separator);
        }
        menu.push(item(lang.pick("Pencereyi göster", "Show window").into(), Action::ShowWindow));
        menu.push(item(lang.pick("Çıkış", "Quit").into(), Action::Quit));
        menu
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_phase_has_an_icon() {
        use Phase::*;
        for phase in [Idle, Connecting, Connected, Reconnecting, Disconnecting, Failed] {
            let icon = icon(phase, 22).expect("simge çizilemedi");
            assert_eq!(icon.data.len(), 22 * 22 * 4);
            assert!(icon.data.chunks(4).any(|argb| argb[0] == 255), "{phase:?} simgesi boş");
        }
    }
}
