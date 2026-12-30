//! Embute os ícones, a versão e o manifesto no executável. Usa o `rc.exe` do SDK (MSVC)
//! ou o `windres` do MinGW (GNU).

fn main() {
    println!("cargo:rerun-if-changed=assets");
    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id("assets/ditado.ico", "1")
        .set_icon_with_id("assets/gravando.ico", "2")
        .set("ProductName", "Ditado")
        .set("FileDescription", "Ditado");
    // Sem manifesto próprio: o MinGW já embute um, e o DPI por monitor é declarado em `main`.
    if let Err(e) = res.compile() {
        panic!("não foi possível compilar os recursos (rc.exe ou windres): {e}");
    }
}
