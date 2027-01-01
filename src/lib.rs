//! OVPN Tray: Linux için OpenVPN arayüzü.
//!
//! Katmanlar:
//! - [`profile`]: `.ovpn` dosyalarını okur, içe aktarır, güvenli hale getirir
//! - [`mgmt`]: OpenVPN yönetim protokolünün satır ayrıştırıcısı
//! - [`link`]: bağlantının durum makinesi (saf mantık, G/Ç yok)
//! - [`session`]: openvpn sürecini başlatır ve yönetim soketiyle konuşur
//! - [`tray`]: sistem tepsisi simgesi ve menüsü
//! - [`editor`]: profili metin düzenleyicisinde açar
//! - [`i18n`]: arayüz dili ve iki dilli metinler
//! - [`app`]: hepsini arayüze bağlar

pub mod app;
pub mod editor;
pub mod format;
pub mod i18n;
pub mod instance;
pub mod link;
pub mod mgmt;
pub mod paths;
pub mod profile;
pub mod session;
pub mod tray;

pub mod ui {
    slint::include_modules!();
}
