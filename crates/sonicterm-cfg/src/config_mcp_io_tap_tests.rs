//! Raw pane data requires an explicit, typed opt-in independent of read scope.

use crate::config::Config;

/// Enabling the server or widening read access alone must never enable byte capture.
#[test]
fn io_tap_requires_a_boolean_opt_in() {
    for section in ["", "[mcp]\nenabled=true\nread='any'", "[mcp]\nio_tap=false"] {
        let config: Config = toml::from_str(section).expect("valid configuration");
        assert!(!config.mcp.io_tap);
    }
    assert!(toml::from_str::<Config>("[mcp]\nio_tap='true'").is_err());
    let config: Config = toml::from_str("[mcp]\nio_tap=true").expect("explicit opt-in");
    assert!(config.mcp.io_tap);
    assert!(toml::from_str::<Config>(&toml::to_string(&config).unwrap()).unwrap().mcp.io_tap);
}
