fn main() {
    println!("cargo:rerun-if-changed=assets/dotplan.ico");

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/dotplan.ico");
        res.set("ProductName", "dotplan");
        res.set(
            "FileDescription",
            "dotplan — Carmack-style plain-text .plan CLI, TUI, MCP & SSH server",
        );
        if let Err(err) = res.compile() {
            panic!("failed to compile Windows icon resource: {err}");
        }
    }
}
