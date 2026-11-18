# Spec Delta

## MODIFIED Requirements

### Requirement: Channel status content
Each status line SHALL report only its own channel's state: the channel's audio level, the channel's speech-recognition buffer indicator, and, when the channel has blocks in flight, the count of blocks in queue. The microphone line SHALL also show a MUTED badge, naming the calling app, while the call mute state is muted. The line SHALL NOT report speech-chunk counts, embedding success/failure counts, buffered embedding counts, stable turn counts, or last-turn details.

#### Scenario: Queue depth for the recognition model
- **WHEN** a channel has accumulated merged blocks awaiting speech recognition
- **THEN** the status block shows the number of blocks pending before the recognition model

#### Scenario: Queue drained
- **WHEN** all blocks waiting for the recognition model have been processed
- **THEN** the pending count is no longer shown (zero/hidden), not a stale count

#### Scenario: Per-channel isolation
- **WHEN** the system channel receives no audio while the microphone channel receives speech
- **THEN** the system line's level, buffer indicator, and counts are unaffected by the microphone channel's activity

#### Scenario: Fast-mode accumulation
- **WHEN** Fast mode embeds speech chunks on the microphone channel
- **THEN** the microphone line shows that channel's level bar, its buffer indicator, and any pending-block count for its queues, without chunk or embedding counters

#### Scenario: No chunk or turn detail
- **WHEN** Fast mode embeds speech chunks on a channel or a stable turn with a match score is published
- **THEN** the line for that channel shows no chunk count, no embedding success/failure counts, no buffered-embedding count, no turn count, and no last-turn label, source, or score

#### Scenario: Latest turn with confidence
- **WHEN** a stable turn is published with a match score
- **THEN** no turn detail, attribution source, or score is rendered in the status block; only the diarization model's blink state and pending-block count update

#### Scenario: Muted in the call
- **WHEN** the call mute state is muted during a recording
- **THEN** the microphone line shows a MUTED badge whose tooltip names the calling app and the Win+Alt+K shortcut, and the system line shows no badge

#### Scenario: Unmuted or unknown
- **WHEN** the call mute state is unmuted or unknown
- **THEN** the microphone line shows no MUTED badge

### Requirement: Per-channel input level indicator
Each channel's line SHALL show a level bar for the audio captured on that channel, so a silent or dead channel is distinguishable from a busy one at a glance. On the microphone line the level SHALL be measured before the call mute gate, and the bar SHALL be drawn greyed while the call mute state is muted. The bar SHALL reflect loudness on a decibel scale with a floor for practical silence, not a raw linear amplitude, and SHALL fall to empty within half a second when no audio arrives for that channel.

#### Scenario: Speech on a channel
- **WHEN** a channel is receiving speech at a normal level
- **THEN** its level bar is visibly filled

#### Scenario: Quiet or silent channel
- **WHEN** a channel receives silence or only room noise
- **THEN** its level bar is empty or near empty without an error or warning treatment

#### Scenario: Audio stops arriving
- **WHEN** no audio has arrived on a channel for half a second
- **THEN** that channel's level bar has fallen to empty instead of holding its last value

#### Scenario: Channels are independent
- **WHEN** one channel is loud while the other is silent
- **THEN** only the loud channel's level bar is filled

#### Scenario: Talking while muted
- **WHEN** the user speaks while the call mute state is muted
- **THEN** the microphone level bar shows the speech level in the greyed treatment, although the recorded microphone audio is silent
