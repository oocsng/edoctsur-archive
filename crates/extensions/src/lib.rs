//! Scans VS Code-format extension directories and extracts declarative contributions
//! (languages, TextMate grammars, colour themes, icon themes).

mod contributions;
mod languages;
mod nls;
mod scan;

pub use contributions::{
    Contributions, GrammarContribution, IconThemeContribution, LanguageContribution,
    ThemeContribution, contributions,
};
pub use languages::LanguageRegistry;
pub use scan::{Extension, scan, user_extensions_dir};
