Feature: Migrate a legacy ADR vault to generic decision records
  Repositories using legacy `vault.adr` configuration and `ADR-*` records can
  preview and apply a deterministic migration to `vault.decisions` and `DEC-*`
  records that passes commit and CI enforcement gates.

  Scenario: Preview and apply a legacy ADR vault migration
    Given a committed legacy ADR vault
    When I run criv migrate --check
    Then the command succeeds
    And stdout contains "would migrate 2 decision(s): `docs/adr` -> `docs/decisions`"
    When I run criv migrate
    Then the command succeeds
    And stdout contains "migrated 2 decision(s): `docs/adr` -> `docs/decisions`"
    When I run criv check
    Then the command succeeds
    When I stage all changes
    And I run criv enforce --stage commit
    Then the command succeeds
