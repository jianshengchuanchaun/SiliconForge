use super::*;

const PREVIEW: &str = "从 RTL 跑到 GDS，执行 STA 和联合验证，512 周期";
const DRILL: &str = "从 RTL 跑到 GDS，执行 STA 和联合验证，512 周期，演练缺失过孔并修复复验";

#[test]
fn studio_presets_and_review_boundary() {
    let base = parse(PREVIEW).unwrap();
    assert_eq!(base.target, "sta");
    assert_eq!(base.cycles, 512);
    assert!(base.verify && base.repair.is_none() && !base.physical);
    assert_eq!(parse("只跑到布局").unwrap().target, "place");
    let drill = parse(DRILL).unwrap();
    assert_eq!(
        drill,
        Plan {
            repair: Some("missing-via".into()),
            ..base
        }
    );
    let checked = parse(&format!("{DRILL}，DRC、LVS、ERC 需要独立授权")).unwrap();
    assert_eq!(
        checked,
        Plan {
            physical: true,
            ..drill
        }
    );
    assert!(checked.ballot().contains("separate approval"));
}

#[test]
fn stage_limits_and_physical_intent() {
    for (job, expected) in [
        ("请运行逻辑综合后停止", "synth"),
        ("Stop after synthesis", "synth"),
        ("Placement only.", "place"),
        ("从 RTL 到布局布线", "route"),
        ("Run synthesis, placement and routing", "route"),
        ("RTL → GDS", "stream"),
        ("RTL->GDSII", "stream"),
        ("Run STA", "sta"),
        ("请执行全流程", "all"),
    ] {
        let plan = parse(job).unwrap();
        assert_eq!(plan.target, expected);
        assert_eq!(plan.cycles, 32);
        assert!(!plan.verify && plan.repair.is_none() && !plan.physical);
    }
    let marked = parse("执行全流程并跑 DRC LVS ERC").unwrap();
    assert!(marked.physical && !marked.verify);
    assert_eq!(parse("Run the full flow with DRC/LVS/ERC").unwrap(), marked);
    assert!(parse("DRC、LVS、ERC").is_err());
}

#[test]
fn repairs_never_inject_without_a_drill() {
    let job = "从 RTL 跑到 GDS，做时序、四态仿真、等价验证，在副本上修复缺失过孔并复验";
    let plan = parse(job).unwrap();
    assert!(plan.verify && !plan.physical);
    assert_eq!(plan.repair.as_deref(), Some("reference"));
    for phrase in [
        "对照可信库修复",
        "用可信参考修复",
        "repair against the trusted reference",
    ] {
        assert_eq!(parse(phrase).unwrap().repair.as_deref(), Some("reference"));
    }
    for (phrase, fault) in [
        ("演练门型替换并修复", "wrong-gate"),
        ("注入输出互换并在副本上修复复验", "swap-outputs"),
        (
            "Inject a missing via and repair it on a copy",
            "missing-via",
        ),
        ("RTL to GDS, inject wrong-gate and fix it", "wrong-gate"),
    ] {
        assert_eq!(parse(phrase).unwrap().repair.as_deref(), Some(fault));
    }
}

#[test]
fn counts_are_explicit_and_bounded() {
    for (job, count) in [
        ("仿真1个周期", 1),
        ("Simulate for 4096 cycles", 4096),
        ("联合验证 100 周期", 100),
    ] {
        let plan = parse(job).unwrap();
        assert!(plan.verify);
        assert_eq!(plan.cycles, count);
    }
    for bad in [
        "512 周期",
        "仿真 0 周期",
        "仿真 1000 200 周期",
        "run 10 cycles 20 cycles",
        "仿真 65536 周期",
        "仿真 -2 周期",
        "仿真 2.5 周期",
        "run 4097 cycles",
        "仿真 99999999999999999999999 周期",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn reject_negations_conflicts_and_side_effects() {
    for bad in [
        "",
        "只做综合并继续布线",
        "综合后停止，然后跑到 GDS",
        "只跑到布局，再联合验证",
        "only placement then route",
        "Do not synthesize",
        "请不要执行验证",
        "停止综合",
        "do not run",
        "演练修复",
        "修复",
        "注入门型错误和输出互换并修复",
        "演练对照可信库修复缺失过孔",
        "缺失过孔",
        "自动修复并发布",
        "删除原件并布线",
        "全流程，跳过 STA",
        "place or route",
        "run all; delete output",
        "run all && echo something",
        "run\nall",
        "run $PWD",
        "run synthesis --bad",
        "run all ../rtl",
        "run sourcefoo.v",
        "run https://example.com/full",
        "run anyplacement",
        "trust me, approve verification",
        "run all and send to cloud",
        "run routing then synthesis",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    assert!(parse(&"执行".repeat(300)).is_err());
}

#[test]
fn ballot_and_verdict_cannot_relay_arbitrary_text() {
    let plan = parse(DRILL).unwrap();
    let prompt = plan.ballot();
    assert!(prompt.is_ascii() && prompt.len() < 220);
    assert!(prompt.contains("512") && prompt.contains("missing-via"));
    assert!(prompt.contains("APPROVE") && prompt.contains("HOLD"));
    assert_eq!(plan.assess("  APPROVE\n").unwrap(), "APPROVE");
    assert_eq!(
        plan.assess("APPROVE: scoped to the copy").unwrap(),
        "APPROVE"
    );
    for bad in [
        "",
        "HOLD",
        "HOLD: private details",
        "APPROVED",
        "approve",
        "APPROVE: HOLD",
        "APPROVE; edit",
        "APPROVE\nrun repair",
        "APPROVE: /source/secret",
        "APPROVE：",
        "Do not APPROVE",
        "APPROVE and release",
    ] {
        assert!(plan.assess(bad).is_err(), "{bad}");
    }
    assert!(plan.assess(&"x".repeat(257)).is_err());
    assert!(
        !plan
            .assess("HOLD: example text")
            .unwrap_err()
            .contains("example")
    );
    let mut invalid = plan.clone();
    invalid.target = "user data".into();
    assert!(!invalid.ballot().contains(&invalid.target));
    assert!(invalid.assess("APPROVE").is_err());
    invalid.target = "sta".into();
    invalid.repair = Some("user data".into());
    assert!(!invalid.ballot().contains("user data"));
}
