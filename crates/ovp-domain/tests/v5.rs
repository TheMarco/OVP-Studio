use ovp_domain::validate::{validate_snapshot, mapped_source_time};
use ovp_format::*;
use ovp_time::{Rational,WireRational};

fn project() -> Project {
    let original: Project=parse_dto(include_str!("../../../OVP-Developer-Kit-v4/fixture/project.json")).unwrap();
    validate_snapshot(&original).unwrap();
    let current=migrate::migrate_v4_to_v5(&original).unwrap();
    assert_eq!(original.schema_version,SCHEMA_VERSION);
    validate_snapshot(&current).unwrap();
    let reopened:Project=parse_dto(&to_pretty_json(&current).unwrap()).unwrap();
    assert_eq!(reopened,current);
    reopened
}
#[test]
fn migration_reverse_freeze_and_bounds(){
    let mut p=project();
    let seq=p.sequences.get_mut("main").unwrap();
    let fps=Rational::from_wire(seq.fps).unwrap();
    let c=seq.clips.values_mut().next().unwrap();
    c.source_in=WireRational::from_reduced(0,1);
    c.speed=WireRational::from_reduced(0,1);
    assert_eq!(mapped_source_time(c,143,fps).unwrap(),Rational::ZERO);
    validate_snapshot(&p).unwrap();
    let c=p.sequences.get_mut("main").unwrap().clips.values_mut().next().unwrap();
    c.speed=WireRational::from_reduced(-1,1);
    c.source_in=Rational::new(c.length as i128-1,1).unwrap().checked_div(fps).unwrap().to_wire_nonneg().unwrap();
    assert_eq!(mapped_source_time(c,c.length-1,fps).unwrap(),Rational::ZERO);
    validate_snapshot(&p).unwrap();
    p.schema_version=SCHEMA_VERSION.into();
    assert!(validate_snapshot(&p).is_err());
    p.schema_version=V5_SCHEMA_VERSION.into();
    p.sequences.get_mut("main").unwrap().clips.values_mut().next().unwrap().source_in=WireRational::from_reduced(0,1);
    assert!(validate_snapshot(&p).is_err());
}
#[test]
fn mixed_rate_child_and_portable_envelope() {
    let mut p=project();
    let mut child=p.sequences["main"].clone();
    child.fps=WireRational::from_reduced(30,1);
    let c=p.sequences.get_mut("main").unwrap().clips.values_mut().next().unwrap();
    c.source=ClipSource::Sequence{sequence_id:"child".into()};
    c.source_in=WireRational::from_reduced(0,1); c.length=48;
    p.sequences.insert("child".into(),child);
    validate_snapshot(&p).unwrap();
    p.schema_version=SCHEMA_VERSION.into();
    assert!(validate_snapshot(&p).is_err());
    let curve: TransitionKind=parse_dto(r#"{"envelope":{"id":"late","version":1,"weights":[0,1000,10000]}}"#).unwrap();
    assert_eq!(curve.video_weight(0.5),Some(0.1));
    assert_eq!(curve.video_weight(0.75),Some(0.55));
}
