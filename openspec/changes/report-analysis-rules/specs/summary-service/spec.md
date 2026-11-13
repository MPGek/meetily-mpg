## ADDED Requirements

### Requirement: Final report applies analysis rules
The final-report system prompt SHALL instruct the model to:
- work out who is who before writing and never merge two people who share a first name;
- treat as decisions only what the group agreed or the person in charge confirmed, and report proposals and disputed claims as proposals;
- report the final state of a decision that was later revised or cancelled;
- name as an action-item owner the person who will do the task, include only committed or assigned tasks, and write "Not specified" when no due date was stated;
- never turn a garbled transcript fragment into a name, product, number or date;
- keep stated numbers, metrics, estimates, dates and system names exactly.

#### Scenario: Proposal is not reported as a decision
- **WHEN** a participant proposes an approach and nobody agrees to it
- **THEN** the prompt instructs the model to report it as a proposal ("X proposed ...; not agreed"), not under decisions

#### Scenario: Owner is the doer
- **WHEN** one participant asks another to talk to a colleague
- **THEN** the prompt instructs the model to give the action item to the participant who will have the talk

### Requirement: Standard meeting template lists open questions
The built-in Standard Meeting template SHALL contain an "Open Questions and Proposals" section listing unagreed proposals, disputed points and open questions with who raised each, and its Discussion Highlights instruction SHALL ask for every substantive topic with positions, numbers and outcome.

#### Scenario: Standard template sections
- **WHEN** the Standard Meeting template is loaded
- **THEN** its sections are Summary, Key Decisions, Action Items, Discussion Highlights, and Open Questions and Proposals
