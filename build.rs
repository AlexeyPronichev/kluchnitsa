fn main() {
    // Встраиваем ресурсы интерфейса прямо в exe: приложение должно работать из любой папки.
    std::env::set_var("SLINT_EMBED_RESOURCES", "true");
    // Стиль fluent без привязки к схеме: светлую или тёмную выбирает переключатель темы.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("не удалось собрать интерфейс Slint");
}
