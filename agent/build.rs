//! Windows file details (name, description, version, icon), shown in Properties, Task Manager and
//! security prompts. Without them the program looks anonymous. No effect on how it runs.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "Easy Remote Connect")
            .set("FileDescription", "Easy Remote Connect - remote control for your own PCs")
            .set("CompanyName", "Easy Remote Connect")
            .set("InternalName", "erc-agent")
            .set("OriginalFilename", "erc-agent.exe");
        res.compile().expect("Windows file details");
    }
}
