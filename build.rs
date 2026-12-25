fn main() {
    println!("cargo:rerun-if-changed=assets");
    slint_build::compile("ui/app.slint").expect("arayüz derlenemedi");
}
