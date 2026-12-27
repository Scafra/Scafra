//! A file with settings is read or refused with an explanation.
#![no_main]
use libfuzzer_sys::fuzz_target;
use scafra::ScafraConfig;
use scafra_config::ConfigLoader;

fuzz_target!(|input: (u8, &str)| {
    let (kind, text) = input;
    let kind = ["yaml", "toml", "properties"][usize::from(kind % 3)];
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::write(folder.path().join(format!("application.{kind}")), text).expect("a file");
    let loader = ConfigLoader::new().framework().root(folder.path()).config_dir(folder.path());
    match loader.load_validated::<ScafraConfig>() {
        Ok(_) => {
            loader.explain().expect("what was read can be explained");
        }
        Err(error) => assert!(!error.to_string().is_empty()),
    }
});
