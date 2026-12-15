use super::*;
use coglet_factory::capability::HabitDecision;

struct LogHost {
    fail: bool,
    logs: Vec<coglet_guest_rust::LogEntry>,
}
impl Host for LogHost {
    fn call(&mut self, operation: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(operation, Operation::Log);
        if self.fail {
            return 3;
        }
        self.logs
            .push(coglet_types::decode_typed("abi::log-entry", bytes).unwrap());
        0
    }
}

#[test]
fn telemetry_refusals_surprises_and_log_failure_do_not_inflate_counts() {
    let mut h = TestHost::new();
    let habit = super::habits::install(&mut h);
    let request = super::habits::request();
    let state = json!({"ready":true,"at":"home","sampled":"none"});
    let mut host = LogHost {
        fail: true,
        logs: Vec::new(),
    };
    let mut run = habit.decide(&request, &state, &[]).unwrap();
    let before = serde_json::to_value(&run).unwrap();
    assert!(matches!(
        run.advance_with_telemetry(&mut Context::new(&mut host, 1, 1, 3), &state, &[], 1,),
        Err(HostError::ResourceExhausted)
    ));
    assert_eq!(serde_json::to_value(&run).unwrap(), before);
    assert!(host.logs.is_empty());
    host.fail = false;
    assert!(matches!(
        run.advance_with_telemetry(&mut Context::new(&mut host, 2, 2, 3), &state, &[], 2,)
            .unwrap(),
        HabitDecision::Act(_)
    ));
    assert_eq!(host.logs.len(), 1);
    assert_eq!(host.logs[0].fields["habit_hit"], Value::Bool(true));
    // Failed prediction and latched abstention never count another avoided call.
    for tick in 3..5 {
        assert!(matches!(
            run.advance_with_telemetry(
                &mut Context::new(&mut host, tick, tick, 3),
                &state,
                &[],
                tick,
            )
            .unwrap(),
            HabitDecision::SlowPlanner { .. }
        ));
    }
    assert_eq!(host.logs.len(), 1);
    let mut run = habit.decide(&request, &state, &[]).unwrap();
    assert!(matches!(
        run.advance_with_telemetry(
            &mut Context::new(&mut host, 5, 5, 3),
            &state,
            std::slice::from_ref(&habit.skill_id),
            5,
        )
        .unwrap(),
        HabitDecision::SlowPlanner { surprise: None }
    ));
    assert_eq!(host.logs.len(), 1);
}
