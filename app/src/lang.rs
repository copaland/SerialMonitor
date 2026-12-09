//! Display language (Korean by default, English selectable).

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Lang {
    #[default]
    Ko,
    En,
}

pub fn set(lang: Lang) {
    ENGLISH.store(lang == Lang::En, Ordering::Relaxed);
}

pub fn en() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// Pick the Korean or English text.
pub fn tr(ko: &'static str, en: &'static str) -> &'static str {
    if self::en() {
        en
    } else {
        ko
    }
}

pub fn title() -> &'static str {
    tr("시리얼 모니터 ⓒ전자명장", "Serial Monitor ⓒ전자명장")
}
