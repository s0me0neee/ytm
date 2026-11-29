//! `gui/src/bindings/`: the TypeScript for every type the page receives or sends,
//! written by `cargo test -p ytm-gui export_bindings` (`bun run bindings`).

use std::path::Path;

use ts_rs::{Config, ExportError, TS};

type Export = fn(&Config) -> Result<(), ExportError>;

#[test]
fn export_bindings() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/bindings");
    // Cleared first so a renamed or removed type leaves no file behind.
    if dir.exists() {
        std::fs::remove_dir_all(&dir).expect("clear bindings");
    }
    // Every integer here fits a JS number; bigint would not survive JSON.parse anyway.
    let cfg = Config::new().with_large_int("number").with_out_dir(dir);
    let exports: &[Export] = &[
        crate::actions::Target::export_all,
        crate::downloads::DownloadsView::export_all,
        crate::downloads::PremiumView::export_all,
        crate::history::HistoryView::export_all,
        crate::library::PlaylistView::export_all,
        crate::lyrics::LyricsView::export_all,
        crate::lyrics::LyricsChoiceView::export_all,
        crate::player::PlaybackStateView::export_all,
        crate::player::QueueEntryView::export_all,
        crate::search::LibraryHit::export_all,
        crate::settings::SettingsView::export_all,
        crate::translate::ConfigView::export_all,
        crate::translate::TranslationView::export_all,
        ytm_core::browse::AlbumPage::export_all,
        ytm_core::browse::ArtistPage::export_all,
        ytm_core::search::SearchPage::export_all,
        ytm_core::search::Suggestions::export_all,
        ytm_core::library::Track::export_all,
    ];
    for export in exports {
        export(&cfg).expect("export");
    }
}
