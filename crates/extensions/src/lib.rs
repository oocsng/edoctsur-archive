//! Scans VS Code-format extension directories and extracts declarative contributions
//! (languages, TextMate grammars, colour themes, icon themes).

mod contributions;
mod icon_theme;
mod languages;
mod nls;
mod scan;

pub use contributions::{
    ColorContribution, CommandContribution, ConfigurationContribution, Contributions,
    GrammarContribution, IconThemeContribution, KeybindingContribution, LanguageContribution,
    MenuItem, SemanticTokenScopeContribution, ThemeContribution, contributions,
};
pub use icon_theme::{Icon, IconTheme};
pub use languages::LanguageRegistry;
pub use scan::{Extension, obsolete, scan, user_extensions_dir};

/// The Code-OSS release edoctsur is built against; extensions check `engines.vscode` against it.
pub const CODE_OSS_VERSION: &str = "1.143.1";

/// Extensions whose language support is provided by a built-in LSP server.
/// Maps lowercased extension id (`publisher.name`) to the built-in server name.
/// The future extension host uses the same list to skip activation.
pub const BUILTIN_COVERED: &[(&str, &str)] = &[
    ("rust-lang.rust-analyzer", "rust-analyzer"),
    ("llvm-vs-code-extensions.vscode-clangd", "clangd"),
    ("golang.go", "gopls"),
    ("detachhead.basedpyright", "basedpyright"),
    ("ms-vscode.powershell", "PowerShellEditorServices"),
];
