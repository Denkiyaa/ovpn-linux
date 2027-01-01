//! Arayüz dili. Rust tarafındaki metinler kullanıldıkları yerde iki dilde
//! yan yana durur; pencerenin sabit metinleri `ui/strings.slint` içindedir.

use std::fs;
use std::io;

use crate::paths;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    Tr,
    En,
}

impl Lang {
    /// Dil seçicideki sırayla; `ui/strings.slint` içindeki `names` ile aynı olmalı
    pub const ALL: [Lang; 2] = [Lang::Tr, Lang::En];

    pub fn code(self) -> &'static str {
        self.pick("tr", "en")
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn pick<T>(self, tr: T, en: T) -> T {
        match self {
            Lang::Tr => tr,
            Lang::En => en,
        }
    }

    /// Kullanıcının seçtiği dil; hiç seçmediyse sistemin dili.
    pub fn load() -> Self {
        let saved = fs::read_to_string(paths::language_file()).unwrap_or_default();
        Self::ALL.into_iter().find(|l| l.code() == saved.trim()).unwrap_or_else(|| {
            let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
                .into_iter()
                .filter_map(|v| std::env::var(v).ok())
                .find(|v| !v.is_empty());
            Self::from_locale(&locale.unwrap_or_default())
        })
    }

    pub fn save(self) -> io::Result<()> {
        let file = paths::language_file();
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(file, self.code())
    }

    /// "tr_TR.UTF-8" -> Türkçe, geri kalan her şey İngilizce
    fn from_locale(locale: &str) -> Self {
        match locale.split(['_', '.', '@']).next() {
            Some("tr") => Lang::Tr,
            _ => Lang::En,
        }
    }
}

/// İki dilde birden tutulan metin. Ekranda kalan bir mesaj, dil değişince
/// yeniden üretilmeden çevrilmiş olur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub tr: String,
    pub en: String,
}

impl Text {
    /// OpenVPN'in kendi yazdığı, çevrilmeyen metin
    pub fn raw(text: &str) -> Self {
        Text { tr: text.to_owned(), en: text.to_owned() }
    }

    pub fn get(&self, lang: Lang) -> &str {
        lang.pick(&self.tr, &self.en)
    }
}

/// `text!("Türkçe {x}", "English {x}")`: `format!` gibi, ama iki dilde.
macro_rules! text {
    ($tr:literal, $en:literal $(,)?) => {
        $crate::i18n::Text { tr: format!($tr), en: format!($en) }
    };
}
pub(crate) use text;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_turkish_locales_default_to_turkish() {
        for (locale, lang) in [
            ("tr_TR.UTF-8", Lang::Tr),
            ("tr", Lang::Tr),
            ("en_US.UTF-8", Lang::En),
            ("trv_TW", Lang::En),
            ("C", Lang::En),
            ("", Lang::En),
        ] {
            assert_eq!(Lang::from_locale(locale), lang, "{locale}");
        }
    }

    #[test]
    fn indexes_match_the_picker_order() {
        for (i, lang) in Lang::ALL.into_iter().enumerate() {
            assert_eq!(lang.index(), i as i32);
        }
    }

    #[test]
    fn text_keeps_both_languages() {
        let name = "ev";
        let t = text!("“{name}” yok", "No “{name}”");
        assert_eq!((t.get(Lang::Tr), t.get(Lang::En)), ("“ev” yok", "No “ev”"));
    }
}
