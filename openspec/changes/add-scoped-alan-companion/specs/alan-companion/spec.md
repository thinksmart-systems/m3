## ADDED Requirements

### Requirement: Scoped submission
M3 SHALL expose only the approved single-company input to the selected backend and SHALL refuse fallback.

#### Scenario: Unsafe input or connection
- **WHEN** a read crosses companies, quota is unknown or exhausted, or the selected connection has retired
- **THEN** no inference is submitted and the reason is explicit

### Requirement: Verbatim verification
M3 SHALL verify each citation against the named, hash-checked excerpt for that ticker.

#### Scenario: Untrusted output
- **WHEN** offline verification receives malformed output, a changed quote or a foreign ticker
- **THEN** verification reports a pending check and preserves previous records

### Requirement: Independent findings
M3 SHALL store completed findings separately from chat and owner judgment.

#### Scenario: Recovery
- **WHEN** a later turn fails, times out or is cancelled and the user clears chat
- **THEN** reopening the company shows the original sources and next question with owner judgment intact
