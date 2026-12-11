fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "gpu-emu")]
    {
        println!("cargo:rerun-if-changed=src/nextbag/kernels.cu");
        cc::Build::new()
            .cpp(true)
            .flag("-x")
            .flag("c++")
            .flag("-std=c++14")
            .file("src/nextbag/kernels.cu")
            .compile("nextbag_emu");
    }
}
