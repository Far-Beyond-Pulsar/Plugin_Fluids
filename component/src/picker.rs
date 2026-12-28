//! The inspector's editor of a fluid's name: the engine's fluids and the
//! `.fluid` files of the project, in one list.

use gpui::{App, Window};
use pulsar_reflection::{BoundPropertyEditor, PropertyEditorArgs, PropertyEditorFactory, UiPropertyEditorHint};
use ui_common::asset_path_editor::{AssetPathValue, name_or_path_editor};
use ui_common::asset_picker::AssetQuery;

use crate::fluids::{self, FluidName};

impl AssetPathValue for FluidName {
    fn from_path(path: String) -> Self {
        Self(path)
    }

    fn path(&self) -> &str {
        self
    }
}

fn editor(args: &PropertyEditorArgs<'_>, window: &mut Window, cx: &mut App) -> BoundPropertyEditor {
    let files = FluidName::EXTENSIONS
        .iter()
        .map(|extension| AssetQuery::extension(*extension));
    let names = fluids::built_in_names();
    name_or_path_editor::<FluidName>(args, "No fluid", names, files.collect(), window, cx)
}

pulsar_reflection::inventory::submit! {
    UiPropertyEditorHint {
        type_id: std::any::TypeId::of::<FluidName>(),
        fn_ptr: pulsar_reflection::erase_property_editor_fn_ptr(editor as PropertyEditorFactory),
    }
}
