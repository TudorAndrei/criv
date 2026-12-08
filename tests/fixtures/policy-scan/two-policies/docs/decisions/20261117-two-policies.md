---
id: DEC-20261117-two-policies
kind: decision
title: Two policies
status: accepted
governs:
  - src/**
policy:
  patterns:
    - id: functions
      language: rust
      pattern: "fn $NAME() { $$$ }"
    - id: structs
      language: rust
      pattern: "struct $NAME;"
---

# Two policies
