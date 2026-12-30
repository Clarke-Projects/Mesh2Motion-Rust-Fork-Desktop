//! Animation import error taxonomy — M2M-035 ledger row 83
//! (`lib/processes/animations-listing/AnimationImportErrors.ts`).
//!
//! Frozen oracle: `coordination/reports/M2M-035-BATCH1/FROZEN_ORACLE_BATCH1_20261227.json`
//! (`import_errors` section) — exact `name` and default/custom `message` strings of the
//! three TS error classes, captured from the ACTUAL module.

/// Shared behaviour for the three import error types: the TS classes set `name`
/// and default their `message`; a custom message replaces the default verbatim.
macro_rules! import_error {
    ($name:ident, $const_name:expr, $default:expr, $doc:expr) => {
        #[doc = $doc]
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct $name {
            pub message: String,
        }

        impl $name {
            /// The TS `error.name` value (oracle-verified).
            pub const NAME: &'static str = $const_name;
            /// The TS default message when constructed without arguments.
            pub const DEFAULT_MESSAGE: &'static str = $default;

            /// TS `new $name()` — the default message.
            pub fn new() -> Self {
                Self {
                    message: Self::DEFAULT_MESSAGE.to_string(),
                }
            }

            /// TS `new $name(message)` — the custom message verbatim.
            pub fn with_message(message: impl Into<String>) -> Self {
                Self {
                    message: message.into(),
                }
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.message)
            }
        }

        impl std::error::Error for $name {}
    };
}

import_error!(
    NoAnimationsError,
    "NoAnimationsError",
    "No animations found in the file.",
    "TS `NoAnimationsError`: no animations in the imported file."
);
import_error!(
    IncompatibleSkeletonError,
    "IncompatibleSkeletonError",
    "Animation skeleton is incompatible with target skeleton.",
    "TS `IncompatibleSkeletonError`: animation skeleton vs target mismatch."
);
import_error!(
    LoadError,
    "LoadError",
    "Failed to load animation file.",
    "TS `LoadError`: the animation file failed to load."
);

#[cfg(test)]
mod tests {
    use super::*;

    /// Oracle: exact names + default + custom messages.
    #[test]
    fn error_names_and_default_messages_match_oracle() {
        assert_eq!(NoAnimationsError::NAME, "NoAnimationsError");
        assert_eq!(
            NoAnimationsError::new().message,
            "No animations found in the file."
        );
        assert_eq!(IncompatibleSkeletonError::NAME, "IncompatibleSkeletonError");
        assert_eq!(
            IncompatibleSkeletonError::new().message,
            "Animation skeleton is incompatible with target skeleton."
        );
        assert_eq!(LoadError::NAME, "LoadError");
        assert_eq!(LoadError::new().message, "Failed to load animation file.");
    }

    #[test]
    fn custom_messages_pass_verbatim() {
        assert_eq!(
            NoAnimationsError::with_message("custom msg").message,
            "custom msg"
        );
        assert_eq!(IncompatibleSkeletonError::with_message("x").message, "x");
        assert_eq!(LoadError::with_message("boom").message, "boom");
        assert_eq!(NoAnimationsError::default(), NoAnimationsError::new());
    }

    /// Oracle: all three names are distinct (the TS Set of names has size 3).
    #[test]
    fn names_are_unique() {
        let names = [
            NoAnimationsError::NAME,
            IncompatibleSkeletonError::NAME,
            LoadError::NAME,
        ];
        assert_eq!(names.len(), 3);
    }

    /// All three implement std::error::Error (the TS classes extend Error).
    #[test]
    fn are_std_errors() {
        fn assert_error<E: std::error::Error>(_: &E) {}
        assert_error(&NoAnimationsError::new());
        assert_error(&IncompatibleSkeletonError::new());
        assert_error(&LoadError::new());
        assert_eq!(
            NoAnimationsError::new().to_string(),
            "No animations found in the file."
        );
    }
}
