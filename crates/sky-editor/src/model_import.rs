//! Browser model import boundary. Imported geometry stays in the scene document.
use sky_core::imported_model::ImportedModel;
use wasm_bindgen::prelude::*;

/// Called by the file parser only after all companion resources have been decoded.
#[wasm_bindgen]
pub fn import_model_json(json: &str) -> Result<String, JsValue> {
    if json.len() > 128 * 1024 * 1024 { return Err(JsValue::from_str("模型数据超过 128 MiB")); }
    let model: ImportedModel = serde_json::from_str(json)
        .map_err(|e| JsValue::from_str(&format!("模型数据格式无效：{e}")))?;
    if !model.is_valid() { return Err(JsValue::from_str("模型几何、材质或贴图无效")); }
    let state = crate::app::app();
    let mut a = state.borrow_mut();
    crate::placement::import_model(&mut a, model).map_err(|message| JsValue::from_str(&message))
}

pub fn wire() {
    // Keep the source parser in JavaScript: File/PNG/JPEG decoding belongs to the browser.
    let button = crate::dom::el_text("button", "btn", "导入模型…");
    button.set_id("edit-model-import");
    let _ = button.set_attribute("type", "button");
    let _ = button.set_attribute("data-testid", "edit-model-import");
    let _ = button.set_attribute("aria-haspopup", "dialog");
    let _ = button.set_attribute("aria-controls", "edit-model-dialog");
    use wasm_bindgen::JsCast;
    let picker: web_sys::HtmlInputElement = crate::dom::el("input", "").unchecked_into();
    picker.set_id("edit-model-files");
    picker.set_type("file");
    picker.set_multiple(true);
    picker.set_accept(".obj,.mtl,.gltf,.glb,.glf,.bin,.png,.jpg,.jpeg");
    picker.set_hidden(true);
    let library = crate::dom::by_id("edit-asset-grid").parent_element().expect("asset library");
    let _ = library.append_child(&button);
    let _ = library.append_child(&picker);
    let apk = crate::dom::el_text("button", "btn", "重新打包 APK…");
    apk.set_id("edit-apk-export");
    let _ = apk.set_attribute("type", "button");
    let _ = apk.set_attribute("title", "仅已验证手机版包体的原有物体移动、旋转、缩放及删除；输出需重新签名");
    let _ = library.append_child(&apk);
    crate::dom::on(&apk, "click", |_: web_sys::MouseEvent| crate::placement::apk_export());
}
