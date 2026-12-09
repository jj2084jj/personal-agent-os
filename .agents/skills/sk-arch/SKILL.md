---
name: sk-arch
description: >-
  Architecture review skill (User-invoked) that detects shallow modules and
  duplicated boundaries to propose Deep Module and explicit facade improvements.
---

# Architecture Improvement Discovery (`sk-arch`)

- Detect shallow wrappers, domain logic leaking into UI/controller layers, and policy validation logic duplicated across two or more locations.
- Do not make large unsolicited code edits; present the top 3–5 candidates in a table: `Target Path | Problem | Proposed Deep Module Interface | Risk`.
- Refactor only Owner-selected candidates using a test-first (TDD) workflow backed by `orch-kit gate`.
