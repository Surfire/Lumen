//! Facade re-exporting [`lumen_win_preview`] with typed [`crate::engine::EngineHandle`] bindings.

pub use lumen_win_preview::*;

use std::path::Path;
use std::sync::atomic::AtomicU64;

impl PdfIndexProvider for crate::engine::EngineHandle {
    fn excerpt(&self, path: &str, query: Option<&str>, max_chars: usize) -> Option<String> {
        crate::engine::EngineHandle::excerpt(self, path, query, None, max_chars)
    }

    fn pdf_matched_page(&self, path: &str, query: Option<&str>) -> Option<usize> {
        crate::engine::EngineHandle::pdf_matched_page(self, path, query)
    }
}

/// Renders a non-hydrating preview package for `path`, reusing `engine` for indexed PDF excerpts
/// when available instead of reopening SQLite on every click.
pub fn render_preview_with_engine(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    engine: Option<&crate::engine::EngineHandle>,
) -> PreviewOutcome {
    render_preview_with_provider(
        path,
        query,
        registry,
        sheet_index,
        engine.map(|eng| eng as &dyn PdfIndexProvider),
    )
}

/// Renders a localized, non-hydrating preview package for `path`, supporting explicit PDF `page`
/// selection (`1`-based, or `0` to auto-select matched page / page 1) and `locale`.
pub fn render_preview_with_options(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    page: usize,
    locale: &str,
    engine: Option<&crate::engine::EngineHandle>,
) -> PreviewOutcome {
    render_preview_with_options_provider(
        path,
        query,
        registry,
        sheet_index,
        page,
        locale,
        engine.map(|eng| eng as &dyn PdfIndexProvider),
    )
}

/// Renders a localized, non-hydrating QuickLook preview package for `path`, supporting folders,
/// `.zip`, `.pptx`, `.url`/`.webloc`, audio/video media, and all standard document/code formats.
pub fn render_quicklook_preview_with_options(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    page: usize,
    locale: &str,
    engine: Option<&crate::engine::EngineHandle>,
) -> PreviewOutcome {
    render_quicklook_preview_with_options_provider(
        path,
        query,
        registry,
        sheet_index,
        page,
        locale,
        engine.map(|eng| eng as &dyn PdfIndexProvider),
    )
}

/// Cancellable variant of [`render_quicklook_preview_with_options`]; returns `None` immediately
/// when `cancel` indicates a newer preview generation has superseded this render.
#[allow(clippy::too_many_arguments)]
pub fn render_quicklook_preview_with_options_cancellable(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    page: usize,
    locale: &str,
    engine: Option<&crate::engine::EngineHandle>,
    cancel: Option<(&AtomicU64, u64)>,
) -> Option<PreviewOutcome> {
    render_quicklook_preview_with_options_cancellable_provider(
        path,
        query,
        registry,
        sheet_index,
        page,
        locale,
        engine.map(|eng| eng as &dyn PdfIndexProvider),
        cancel,
    )
}
