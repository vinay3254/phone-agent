/// Built-in Android app alias registry + dynamic package resolver.
pub struct AppRegistry;

const KNOWN_ALIASES: &[(&str, &str)] = &[
    ("settings", "com.android.settings"),
    ("chrome", "com.android.chrome"),
    ("browser", "com.android.chrome"),
    ("camera", "com.android.camera2"),
    ("clock", "com.google.android.deskclock"),
    ("alarm", "com.google.android.deskclock"),
    ("calculator", "com.google.android.calculator"),
    ("calendar", "com.google.android.calendar"),
    ("contacts", "com.google.android.contacts"),
    ("dialer", "com.google.android.dialer"),
    ("phone", "com.google.android.dialer"),
    ("messages", "com.google.android.apps.messaging"),
    ("sms", "com.google.android.apps.messaging"),
    ("files", "com.google.android.documentsui"),
    ("photos", "com.google.android.apps.photos"),
    ("maps", "com.google.android.apps.maps"),
    ("gmail", "com.google.android.gm"),
    ("youtube", "com.google.android.youtube"),
    ("whatsapp", "com.whatsapp"),
    ("telegram", "org.telegram.messenger"),
];

impl AppRegistry {
    /// Resolve a package name or friendly app alias against known aliases
    /// and optionally against installed packages on the device.
    pub fn resolve(name_or_pkg: &str, installed: &[String]) -> String {
        let trimmed = name_or_pkg.trim();
        let lower = trimmed.to_lowercase();

        // Already looks like a reverse-domain package name
        if trimmed.contains('.') {
            return trimmed.to_string();
        }

        // Exact alias match, preferring an installed package if available
        if let Some((_, pkg)) = KNOWN_ALIASES.iter().find(|(alias, _)| *alias == lower) {
            if installed.is_empty() || installed.iter().any(|p| p == pkg) {
                return (*pkg).to_string();
            }
        }

        // Fuzzy substring match against installed packages
        if let Some(found) = installed.iter().find(|p| p.to_lowercase().contains(&lower)) {
            return found.clone();
        }

        // Fallback to alias table even if installed list wasn't fetched
        if let Some((_, pkg)) = KNOWN_ALIASES.iter().find(|(alias, _)| *alias == lower) {
            return (*pkg).to_string();
        }

        trimmed.to_string()
    }
}
