//! Schema 47: the text comparator's font size and line-ending display.
use super::{decode_preferences, encode_preferences};
use midnight_core::{CompareDirectoriesPreferences, UserPreferences, ViewerPreferences};
use serde_json::{Value, json};

fn stored(preferences: &UserPreferences) -> Value {
    serde_json::from_slice(&encode_preferences(preferences.clone()).unwrap()).unwrap()
}

fn decoded(value: &Value) -> std::io::Result<UserPreferences> {
    decode_preferences(&serde_json::to_vec(value).unwrap())
}

fn chosen(font_size: Option<u16>, line_endings: bool) -> UserPreferences {
    UserPreferences {
        viewer: ViewerPreferences {
            comparison_font_size: font_size,
            comparison_line_endings: line_endings,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn either_choice_writes_schema_47_and_round_trips() {
    for (font_size, line_endings) in [(Some(18), false), (None, true), (Some(8), true)] {
        let preferences = chosen(font_size, line_endings);
        let value = stored(&preferences);
        assert_eq!(value["version"], 47);
        assert_eq!(
            value["viewer"].get("comparison_font_size"),
            font_size.map(|size| json!(size)).as_ref()
        );
        // Written only when shown.
        assert_eq!(
            value["viewer"].get("comparison_line_endings"),
            line_endings.then_some(json!(true)).as_ref()
        );
        // The fields that earlier schemas require are present.
        assert!(value.get("dark_theme").is_some() && value.get("light_theme").is_some());
        assert_eq!(decoded(&value).unwrap(), preferences);
    }
}

#[test]
fn the_defaults_and_older_schemas_read_without_them() {
    let value = stored(&UserPreferences::default());
    assert!(value.get("viewer").is_none_or(|viewer| {
        viewer.get("comparison_font_size").is_none()
            && viewer.get("comparison_line_endings").is_none()
    }));
    // Schema 46, written for another choice, reads as the defaults.
    let schema_46 = stored(&UserPreferences {
        compare_directories: CompareDirectoriesPreferences {
            recursive: !CompareDirectoriesPreferences::default().recursive,
            ..Default::default()
        },
        viewer: ViewerPreferences {
            wrap: true,
            ..Default::default()
        },
        ..Default::default()
    });
    assert_eq!(schema_46["version"], 46);
    let viewer = decoded(&schema_46).unwrap().viewer;
    assert_eq!(viewer.comparison_font_size, None);
    assert!(!viewer.comparison_line_endings);
}

#[test]
fn hostile_or_misplaced_values_are_refused() {
    let value = stored(&chosen(Some(18), true));
    for size in [
        json!(0),
        json!(7),
        json!(49),
        json!(-1),
        json!(12.5),
        json!("18"),
    ] {
        let mut wrong = value.clone();
        wrong["viewer"]["comparison_font_size"] = size;
        assert!(decoded(&wrong).is_err());
    }
    // Hidden line endings are not written; a written false is malformed.
    let mut hidden = value.clone();
    hidden["viewer"]["comparison_line_endings"] = json!(false);
    assert!(decoded(&hidden).is_err());
    let mut null = value.clone();
    null["viewer"]["comparison_font_size"] = Value::Null;
    assert!(decoded(&null).is_err());
    // Schema 47 without its fields, and the fields in an older schema.
    let mut missing = value.clone();
    let viewer = missing["viewer"].as_object_mut().unwrap();
    viewer.remove("comparison_font_size");
    viewer.remove("comparison_line_endings");
    assert!(decoded(&missing).is_err());
    let mut older = stored(&UserPreferences {
        compare_directories: CompareDirectoriesPreferences {
            recursive: !CompareDirectoriesPreferences::default().recursive,
            ..Default::default()
        },
        ..Default::default()
    });
    assert_eq!(older["version"], 46);
    assert!(decoded(&older).is_ok());
    older["viewer"]["comparison_font_size"] = json!(18);
    assert!(decoded(&older).is_err());
}

#[test]
fn an_out_of_range_size_is_not_saved() {
    assert!(encode_preferences(chosen(Some(49), false)).is_err());
    assert!(encode_preferences(chosen(Some(7), false)).is_err());
}
