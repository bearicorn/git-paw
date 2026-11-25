// Input for `tests/struct_literal_audit.rs`: a covered struct built outside
// its module with every field listed and no `..` base. The audit must flag
// it. Not compiled.

fn config() -> PawConfig {
    PawConfig {
        default_cli: None,
        mouse: Some(true),
    }
}
