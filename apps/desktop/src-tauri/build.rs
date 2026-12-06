fn main() {
    // Cargo 默认不会感知 frontendDist 目录中的文件变化，可能复用旧的
    // Tauri 内嵌资源，导致新编译的 EXE 仍然回退到 devUrl localhost:1420。
    println!("cargo:rerun-if-changed=../dist");
    // 直接 `cargo build --release` 不会启用 custom-protocol，Tauri 会按开发模式
    // 读取 devUrl（http://127.0.0.1:0）而不是内嵌前端资源。
    if std::env::var("PROFILE").as_deref() == Ok("release")
        && std::env::var_os("CARGO_FEATURE_CUSTOM_PROTOCOL").is_none()
    {
        println!(
            "cargo:warning=release 构建未启用 custom-protocol，生成的 EXE 会加载 devUrl 而无法显示界面；请使用 `npm --prefix apps/desktop run build:exe` 或 `cargo build --release -p ssh-forward-desktop --features custom-protocol`。"
        );
    }
    tauri_build::build()
}
