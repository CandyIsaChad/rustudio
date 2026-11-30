//! The player's compiled-in fast variable defaults.

use std::collections::HashMap;

/// Every fast variable's compiled-in default in the Windows player of one
/// build, by full name (`DFIntLuaGcMaxKb`): assets/engine-flag-defaults.json,
/// dumped by tools/engine_flag_defaults.py from the flag table in
/// RobloxPlayerBeta.exe.
fn engine_defaults() -> &'static HashMap<String, String> {
    static DEFAULTS: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
    DEFAULTS.get_or_init(|| {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../../../assets/engine-flag-defaults.json")).unwrap_or_default();
        v.get("flags")
            .and_then(|f| f.as_object())
            .map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
            .unwrap_or_default()
    })
}

/// The engine default of fast variable `name` (no prefix) of any kind, as
/// `settings():GetFVariable` reads it: the plain, D- and S-prefixed Flag,
/// Int, String and Log names in that order.
pub fn engine_variable(name: &str) -> Option<&'static str> {
    let d = engine_defaults();
    ["F", "DF", "SF"]
        .iter()
        .flat_map(|scope| ["Flag", "Int", "String", "Log"].map(|kind| format!("{scope}{kind}{name}")))
        .find_map(|full| d.get(&full).map(String::as_str))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Engine defaults scripts and the physics step rely on, as the
    /// player's flag table holds them (DFIntMaxMissedWorldStepsRemembered 12
    /// matches mech::MAX_PHYSICS_STEPS, read from Studio's disassembly).
    #[test]
    fn engine_defaults_come_from_the_players_flag_table() {
        assert_eq!(engine_variable("LuaAppErrorReporterRateLimitThreshold"), Some("10"));
        assert_eq!(engine_variable("LuaAppErrorReporterRateLimitIntervalInSec"), Some("5"));
        assert_eq!(engine_variable("MaxMissedWorldStepsRemembered"), Some("12"));
        assert_eq!(engine_variable("LuaGcMaxKb"), Some("200"));
        assert_eq!(engine_variable("NoSuchVariableAnywhere"), None);
    }
}
