use coglet_transform::{PROFILE, Pins, READ_PROFILE, Refuse, rewrite};
#[test]
fn read_transform_is_explicit_and_retains_distinct_identity() {
    let bytes = wat::parse_str(include_str!("../../../conformance/abi-1.2/read.wat")).unwrap();
    assert_eq!(
        rewrite(&bytes, &Pins::default()).unwrap_err(),
        Refuse::Unsupported("import")
    );
    let pins = Pins {
        profile: READ_PROFILE.into(),
        ..Pins::default()
    };
    let out = rewrite(&bytes, &pins).unwrap();
    assert_eq!(out.output, bytes);
    assert_eq!(out.record.profile, READ_PROFILE);
    assert_eq!(out.record.parameters.profile, READ_PROFILE);
    assert_ne!(out.record.profile, PROFILE);
    let mixed =
        wat::parse_str(include_str!("../../../conformance/abi-1.2/read-and-db.wat")).unwrap();
    assert_eq!(
        rewrite(&mixed, &pins).unwrap_err(),
        Refuse::Unsupported("import")
    );
}
#[test]
fn read_transform_does_not_admit_aliases_or_db_style_signatures() {
    let pins = Pins {
        profile: READ_PROFILE.into(),
        ..Pins::default()
    };
    for import in [
        r#"(import "coglet_v0" "read" (func (param i32 i32 i32 i32) (result i32)))"#,
        r#"(import "coglet_v0" "reads" (func (param i32 i32) (result i32)))"#,
        r#"(import "coglet_v0" "read" (func (param i32 i32) (result i64)))"#,
    ] {
        let bytes = wat::parse_str(format!("(module {import})")).unwrap();
        assert_eq!(
            rewrite(&bytes, &pins).unwrap_err(),
            Refuse::Unsupported("import")
        );
    }
}
