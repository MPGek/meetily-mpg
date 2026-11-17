# Spec Delta

## ADDED Requirements

### Requirement: Delete control per confirmed speaker
Each confirmed-speaker group in the voiceprint browser SHALL offer a Delete control next to "Replace speaker across meetings", enabled whatever the speaker's prototype count. Activating it SHALL require a confirmation that names the speaker, says its meetings will show an anonymous speaker instead, and says the action cannot be undone. After deletion the browser SHALL refresh its groups, counts and storage summary.

#### Scenario: Control shown for a speaker with no prototypes
- **WHEN** the browser lists "Alex Shingel — 0 prototypes"
- **THEN** the group SHALL show an enabled Delete control

#### Scenario: Confirmation names the speaker
- **WHEN** the user activates Delete on "Piskun"
- **THEN** the browser SHALL ask for confirmation naming "Piskun", stating that meetings will show an anonymous speaker and that the action cannot be undone, before deleting anything

#### Scenario: Cancelling deletes nothing
- **WHEN** the user dismisses the delete confirmation
- **THEN** the speaker SHALL remain and the browser SHALL stay in its previous state

#### Scenario: Browser reflects the deletion
- **WHEN** the user confirms deleting a speaker with 5 prototypes
- **THEN** that speaker's group SHALL disappear, the speaker count SHALL drop by one and the prototype count by 5 in the storage summary, and other groups SHALL be unchanged

#### Scenario: Failure is shown
- **WHEN** the delete operation fails
- **THEN** the browser SHALL show the error and keep the speaker's group
