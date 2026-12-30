use super::*;

#[tokio::test]
async fn a_full_writer_drops_steps_without_waiting_for_space() {
    let (writer, mut reader) = mpsc::channel(1);
    let occupied = Message::TurnDone {
        turn_id: "old".into(),
    };
    writer.try_send(occupied.clone()).unwrap();
    let mut progress = Progress {
        next: Some(ProgressStep::Thinking),
        ..Default::default()
    };
    // No reader runs: waiting for capacity would hang this synchronous call.
    let asked = Instant::now();
    assert_eq!(progress.flush("t", &writer), None);
    println!("full writer: {:?}", asked.elapsed());
    assert!(!progress.emitted);
    assert_eq!(reader.recv().await, Some(occupied));
    assert!(reader.try_recv().is_err());
    // The next real step, rather than an automatic retry, gets the free space.
    progress.next = Some(ProgressStep::Reading);
    assert_eq!(progress.flush("t", &writer), None);
    assert_eq!(
        reader.recv().await,
        Some(Message::TurnProgress {
            turn_id: "t".into(),
            step: ProgressStep::Reading,
        })
    );
}

#[tokio::test]
async fn measure_first_step_enqueue_without_waiting_for_the_writer() {
    let (writer, mut reader) = mpsc::channel(1);
    let asked = std::time::Instant::now();
    for _ in 0..10_000 {
        let mut progress = Progress {
            next: Some(ProgressStep::Thinking),
            ..Default::default()
        };
        assert_eq!(progress.flush("t", &writer), None);
        assert!(reader.try_recv().is_ok());
    }
    println!(
        "first step enqueue + receive: {:?} a pair",
        asked.elapsed() / 10_000
    );
}
