//! Иконка и требование прав внутрь установщика.
fn main() {
    embed_resource::compile("assets/setup.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("не удалось вложить ресурсы установщика");
}
