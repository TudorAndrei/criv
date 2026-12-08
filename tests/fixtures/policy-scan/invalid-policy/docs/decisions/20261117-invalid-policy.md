---
id: DEC-20261117-invalid-policy
kind: decision
title: Invalid policy
status: accepted
governs:
  - src/**
policy:
  patterns:
    - id: invalid
      language: rust
      rule: "not: [valid"
---

# Invalid policy
