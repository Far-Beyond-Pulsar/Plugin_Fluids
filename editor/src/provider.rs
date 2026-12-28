//! What the editor knows of `.fluid` files: their type and the tab they open
//! in.

use std::path::PathBuf;
use std::sync::Arc;

use fluids_component::fluids::FluidFile;
use fluids_component::fluids::file::EXTENSION;
use gpui::{App, AppContext as _, Window};
use plugin_editor_api::file_types::copy_file_for_cook;
use plugin_editor_api::{EditorId, EditorMetadata, FileStructure, FileTypeDefinition, FileTypeId, PluginError};
use plugin_manager::{BuiltinEditorProvider, EditorContext};
use rust_i18n::t;
use ui::IconName;
use ui::dock::PanelView;

use crate::panel::FluidEditor;

/// The provider's id.
pub const PROVIDER: &str = "fluid-files";
pub(crate) const EDITOR: &str = "fluid";

/// Opens `.fluid` files. The root crate registers it.
pub struct FluidFilesProvider;

impl BuiltinEditorProvider for FluidFilesProvider {
    fn provider_id(&self) -> &str {
        PROVIDER
    }

    fn file_types(&self) -> Vec<FileTypeDefinition> {
        vec![FileTypeDefinition {
            id: FileTypeId::new(EXTENSION),
            extension: EXTENSION.to_owned(),
            display_name: t!("Fluids.File.Type").to_string(),
            icon: IconName::Droplet,
            color: gpui::rgb(0x0038_BDF8).into(),
            structure: FileStructure::Standalone,
            default_content: serde_json::to_value(FluidFile::default()).unwrap_or_default(),
            creation_directory: Some("fluids".to_owned()),
            // What it names is found by the plugin's `PathFileReader`.
            cook: copy_file_for_cook,
            categories: vec![t!("Fluids.File.Category").to_string()],
        }]
    }

    fn editors(&self) -> Vec<EditorMetadata> {
        vec![EditorMetadata {
            id: EditorId::new(EDITOR),
            display_name: t!("Fluids.File.Editor").to_string(),
            supported_file_types: vec![FileTypeId::new(EXTENSION)],
        }]
    }

    fn can_handle(&self, editor_id: &EditorId) -> bool {
        editor_id.as_str() == EDITOR
    }

    fn create_editor(
        &self,
        file: PathBuf,
        context: &EditorContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Arc<dyn PanelView>, PluginError> {
        let undo = &context.services.undo;
        Ok(Arc::new(cx.new(|cx| FluidEditor::new(file, Some(undo), window, cx))))
    }
}
