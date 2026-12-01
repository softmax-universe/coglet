import type { DeviceKind, FaceExpression, VisualTelemetry } from '../model/types';

export function SoftmaxFaceSvg({
  expression,
  size = 42,
  pulse = false,
}: {
  expression: FaceExpression;
  size?: number;
  pulse?: boolean;
}) {
  const eyeHeight = expression === 'thinking' ? 28 : expression === 'happy' ? 66 : 82;
  const eyeY = expression === 'thinking' ? 415 : 390;

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 1024 1024"
      aria-label={`Softmax Face ${expression}`}
      style={{
        filter: pulse ? 'drop-shadow(0 0 12px rgba(135,239,188,0.55))' : undefined,
        flexShrink: 0,
      }}
    >
      <defs>
        <linearGradient id="faceGrad" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stopColor="#9AF7CA" />
          <stop offset="100%" stopColor="#65D9A3" />
        </linearGradient>
      </defs>
      {/* Official Softmax Mac squircle geometry */}
      <rect x="172" y="172" width="680" height="680" rx="280" fill="url(#faceGrad)" />
      {/* Eyes */}
      <rect x="352" y={eyeY} width="62" height={eyeHeight} rx="31" fill="#0F1815" />
      <rect x="610" y={eyeY} width="62" height={eyeHeight} rx="31" fill="#0F1815" />
      {/* Mouth / Expression */}
      {expression === 'happy' ? (
        <path
          d="M412 580 Q512 690 612 580"
          fill="none"
          stroke="#0F1815"
          strokeWidth="28"
          strokeLinecap="round"
        />
      ) : expression === 'concerned' ? (
        <path
          d="M424 624 Q512 560 600 624"
          fill="none"
          stroke="#0F1815"
          strokeWidth="26"
          strokeLinecap="round"
        />
      ) : expression === 'speaking' ? (
        <rect x="446" y="556" width="132" height="68" rx="34" fill="#0F1815" />
      ) : (
        <rect x="424" y="582" width="176" height="22" rx="11" fill="#0F1815" />
      )}
    </svg>
  );
}

export function DeviceStageIllustration({
  deviceKind,
  telemetry,
  partitioned,
}: {
  deviceKind: DeviceKind;
  telemetry: VisualTelemetry;
  partitioned: boolean;
}) {
  if (deviceKind === 'mac') {
    return (
      <svg width="124" height="84" viewBox="0 0 124 84" aria-hidden="true" style={{ flexShrink: 0 }}>
        {/* Laptop screen bezel */}
        <rect x="10" y="4" width="104" height="66" rx="8" fill="#0B1310" stroke="#355246" strokeWidth="1.5" />
        {/* Split screen: Left Blender 3D viewport, Right Face Companion */}
        <rect x="15" y="10" width="58" height="54" rx="4" fill="#0D1815" stroke="#22362E" strokeWidth="1" />
        {/* Isometric floor grid in Blender */}
        <path
          d="M22 48 L44 36 L66 48 L44 59 Z M33 42 L55 53.5 M55 42 L33 53.5"
          fill="none"
          stroke="rgba(135,239,188,0.22)"
          strokeWidth="0.9"
        />
        {/* Torus materializes when learned! */}
        {telemetry.blenderHasTorus ? (
          <g>
            <ellipse
              cx="44"
              cy="41"
              rx="15"
              ry="9"
              fill="rgba(135,239,188,0.16)"
              stroke="#87EFBC"
              strokeWidth="2.2"
            />
            <ellipse cx="44" cy="41" rx="6" ry="3.2" fill="#0D1815" stroke="#87EFBC" strokeWidth="1.2" />
          </g>
        ) : (
          <rect
            x="38"
            y="36"
            width="12"
            height="12"
            rx="1.5"
            fill="rgba(155,179,167,0.14)"
            stroke="rgba(155,179,167,0.45)"
            strokeDasharray="2 2"
            strokeWidth="1"
          />
        )}
        {/* Right side: Companion Face */}
        <g transform="translate(77, 17)">
          <SoftmaxFaceSvg expression={telemetry.macFaceExpression} size={32} pulse={telemetry.voiceActive} />
        </g>
        {/* Voice waveform bars */}
        {telemetry.voiceActive && (
          <g fill="#87EFBC">
            <rect x="82" y="54" width="3" height="6" rx="1.5" />
            <rect x="88" y="51" width="3" height="10" rx="1.5" />
            <rect x="94" y="53" width="3" height="8" rx="1.5" />
            <rect x="100" y="55" width="3" height="5" rx="1.5" />
          </g>
        )}
        {/* Laptop base */}
        <path d="M4 72 H120 L115 79 H9 Z" fill="#172620" stroke="#355246" strokeWidth="1.2" />
        <rect x="52" y="73.5" width="20" height="2" rx="1" fill="#355246" />
      </svg>
    );
  }

  if (deviceKind === 'phone') {
    return (
      <svg width="70" height="86" viewBox="0 0 70 86" aria-hidden="true" style={{ flexShrink: 0 }}>
        <rect x="14" y="3" width="42" height="80" rx="10" fill="#0B1310" stroke="#355246" strokeWidth="1.6" />
        <rect x="27" y="8" width="16" height="3.5" rx="1.75" fill="#23372F" />
        <g transform="translate(19, 22)">
          <SoftmaxFaceSvg expression={telemetry.phoneFaceExpression} size={32} />
        </g>
        <rect x="26" y="75" width="18" height="2.2" rx="1.1" fill="#355246" />
      </svg>
    );
  }

  if (deviceKind === 'dog') {
    const scanColor = partitioned
      ? 'rgba(255,107,123,0.3)'
      : telemetry.dogAlert
        ? 'rgba(255,143,107,0.32)'
        : 'rgba(135,239,188,0.18)';
    const eyeColor = partitioned ? '#FF6B7B' : telemetry.dogAlert ? '#FF8F6B' : '#87EFBC';

    return (
      <svg width="118" height="82" viewBox="0 0 118 82" aria-hidden="true" style={{ flexShrink: 0 }}>
        {/* LiDAR / Camera frustum */}
        <path d="M84 26 L114 10 L114 44 Z" fill={scanColor} />
        {/* Tail */}
        <path d="M22 36 L11 23" stroke="#5E7A6F" strokeWidth="3.5" strokeLinecap="round" />
        {/* Legs */}
        <path
          d="M32 48 L24 72 M42 48 L47 72 M64 48 L59 72 M72 48 L80 72"
          stroke="#486358"
          strokeWidth="4"
          strokeLinecap="round"
        />
        {/* Chassis */}
        <rect x="22" y="28" width="54" height="23" rx="7" fill="#15241E" stroke="#3D5A4E" strokeWidth="1.5" />
        {/* Sensor pack */}
        <rect x="35" y="22" width="22" height="7" rx="3" fill="#21352D" stroke="#486358" strokeWidth="1" />
        {/* Head */}
        <rect x="68" y="16" width="22" height="21" rx="6" fill="#231D36" stroke="#B898F8" strokeWidth="1.4" />
        <circle cx="82" cy="25" r="3" fill={eyeColor} />
      </svg>
    );
  }

  if (deviceKind === 'hosted') {
    const busy = telemetry.factoryTicketState === 'building' || telemetry.factoryTicketState === 'gate_running';
    return (
      <svg width="106" height="84" viewBox="0 0 106 84" aria-hidden="true" style={{ flexShrink: 0 }}>
        {/* 3 server blades */}
        {[8, 32, 56].map((y, idx) => (
          <g key={y}>
            <rect x="8" y={y} width="90" height="20" rx="5" fill="#111C18" stroke="#31493F" strokeWidth="1.3" />
            <circle
              cx="19"
              cy={y + 10}
              r="3"
              fill={idx === 1 && busy ? '#FF8F6B' : idx === 0 ? '#B898F8' : '#87EFBC'}
            />
            <rect x="28" y={y + 7} width="34" height="6" rx="2" fill="rgba(135,239,188,0.12)" />
            <rect
              x="28"
              y={y + 7}
              width={idx === 1 && busy ? 28 : 18 + idx * 4}
              height="6"
              rx="2"
              fill={idx === 1 && busy ? '#FF8F6B' : idx === 0 ? '#B898F8' : '#63D2F5'}
            />
            <circle cx="82" cy={y + 10} r="1.5" fill="#526C60" />
            <circle cx="89" cy={y + 10} r="1.5" fill="#526C60" />
          </g>
        ))}
      </svg>
    );
  }

  // Universe Gridbot 8x8 mini arena
  const cell = 9;
  return (
    <svg width="86" height="84" viewBox="0 0 86 84" aria-hidden="true" style={{ flexShrink: 0 }}>
      <rect x="5" y="4" width="76" height="76" rx="8" fill="#0A1210" stroke="#31493F" strokeWidth="1.4" />
      <g transform="translate(7, 6)">
        {Array.from({ length: 8 }).map((_, gx) =>
          Array.from({ length: 8 }).map((__, gy) => (
            <rect
              key={`${gx}-${gy}`}
              x={gx * cell}
              y={gy * cell}
              width={cell - 1.5}
              height={cell - 1.5}
              rx="1.5"
              fill="rgba(135,239,188,0.06)"
            />
          )),
        )}
        {/* Goal cell */}
        <rect
          x={telemetry.gridbotGoal.x * cell}
          y={telemetry.gridbotGoal.y * cell}
          width={cell - 1.5}
          height={cell - 1.5}
          rx="2"
          fill="rgba(245,183,126,0.65)"
        />
        {/* Robot cell */}
        <rect
          x={telemetry.gridbotPos.x * cell}
          y={telemetry.gridbotPos.y * cell}
          width={cell - 1.5}
          height={cell - 1.5}
          rx="2.5"
          fill="#87EFBC"
        />
      </g>
    </svg>
  );
}
