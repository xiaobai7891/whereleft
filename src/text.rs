//! Every word the user sees, in Chinese and English.

use windows::Win32::Globalization::GetUserDefaultUILanguage;

use crate::config::LangChoice;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    pub fn pick(choice: LangChoice) -> Self {
        const CHINESE: u16 = 0x04;
        match choice {
            LangChoice::Zh => Self::Zh,
            LangChoice::En => Self::En,
            // the low 10 bits are the language without its region
            LangChoice::System if unsafe { GetUserDefaultUILanguage() } & 0x3ff == CHINESE => Self::Zh,
            LangChoice::System => Self::En,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Text {
    Recent,
    Restore,
    Settings,
}

pub fn t(lang: Lang, text: Text) -> &'static str {
    let (zh, en) = match text {
        Text::Recent => ("最近目录", "Recent folders"),
        Text::Restore => ("开机还原", "Restore"),
        Text::Settings => ("设置", "Settings"),
    };
    match lang {
        Lang::Zh => zh,
        Lang::En => en,
    }
}
