fn main() {
    println!("cargo::rerun-if-changed=packaging/windows/enxame.ico");
    // O ícone do executável; a janela também usa o de número 1.
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon_with_id("packaging/windows/enxame.ico", "1")
        .set("ProductName", "Enxame")
        .set("FileDescription", "Enxame")
        .compile()
        .expect("não gravei o ícone no executável");
}
