# Proposal

## Why

Blocks named from the Teams call window (`(Teams)`) have no confirm button, so the user cannot mark a correct Teams name as checked. Adding the button alone is not enough: confirming today pins the speaker the block's cluster is bound to, not the name the block shows. A Teams row match ("Ivan") on a cluster bound to "Alex" would become "Alex" after confirming. A voiceprint row match that differs from its cluster's binding has the same bug.

## What Changes

- Confirming a block confirms the speaker the block displays, resolved in the display order (override, user cluster, Teams row, Teams cluster, voiceprint row, auto cluster).
- The cluster binding flips to user provenance only when the cluster is bound to that same speaker. Otherwise only the block is confirmed (per-block override), also when "apply to all" is chosen.
- The confirm button and the "re-select the same name = confirm" shortcut also apply to `(Teams)` names.
- Confirming still enrolls no voiceprints offline.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `speaker-identity-registry`: "Confirm an auto-assigned binding as correct" covers Teams-named blocks and confirms the displayed speaker.

## Impact

- `frontend/src-tauri/src/database/repositories/speaker/binding.rs`: `confirm_speaker_binding` resolves the displayed speaker.
- `frontend/src/components/VirtualizedTranscriptView.tsx`: confirm affordance for `matchedBy === 'teams'`.
- No migration, no IPC change.
