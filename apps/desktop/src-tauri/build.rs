fn main() {
    // Cargo 默认不会感知 frontendDist 目录中的文件变化，可能复用旧的
    // Tauri 内嵌资源，导致新编译的 EXE 仍然回退到 devUrl localhost:1420。
    println!("cargo:rerun-if-changed=../dist");
    tauri_build::build()
}
