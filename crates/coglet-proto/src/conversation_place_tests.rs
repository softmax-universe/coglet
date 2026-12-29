use super::*;

fn place() -> PresencePlace {
    PresencePlace {
        id: "app:editor".into(),
        device: None,
        attribution: DeviceAttribution::Unknown,
        name: "Editor".into(),
        icon: None,
        coglets: vec![],
        in_front: true,
    }
}
#[tokio::test]
async fn place_snapshot_roundtrips_with_extended_marker_and_closed_bounds() {
    let message = Message::PlacePresence {
        revision: 4,
        places: vec![place()],
        pending_updates: vec![],
    };
    let mut bytes = Vec::new();
    write(&mut bytes, &message).await.unwrap();
    assert_ne!(bytes[0] & 0x80, 0);
    assert_eq!(read(&mut bytes.as_slice()).await.unwrap(), message);
    bytes[0] &= 0x7f;
    assert!(read(&mut bytes.as_slice()).await.is_err());
    let duplicate = Message::PlacePresence {
        revision: 4,
        places: vec![place(), place()],
        pending_updates: vec![],
    };
    assert!(!duplicate.valid());
    let mut inferred = place();
    inferred.attribution = DeviceAttribution::Inferred;
    assert!(!inferred.valid(), "inference requires an attributed device");
    inferred.device = Some(iroh::SecretKey::generate().public().to_string());
    assert!(inferred.valid());
    inferred.name = "\n".into();
    assert!(!inferred.valid());
    assert!(
        Message::Hello {
            versions: OFFER_V9.to_vec()
        }
        .valid()
    );
    assert!(
        OFFER_V9.len() <= 8,
        "older Hello parsers retain their bound"
    );
    assert!(
        Message::Hello {
            versions: OFFER_MAC_MOODS.to_vec()
        }
        .valid()
    );
    // Adding rich moods must not downgrade a router that stops at v9 or v7.
    for router in [&SUPPORTED_V9[..], &OFFER_V7[..]] {
        let best = |offer: &[u32]| offer.iter().copied().filter(|v| router.contains(v)).max();
        assert_eq!(best(&OFFER_MAC_MOODS), router.iter().copied().max());
    }
}
