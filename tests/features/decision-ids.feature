Feature: Name decisions by date and title
  Every decision takes the id DEC-YYYYMMDD-slug from its date and title, and
  its file is that id without "DEC-". Decisions written on parallel branches
  therefore do not collide.

  Scenario: Create the draft of a new decision
    Given an initialized vault
    When I create the decision "Use: a merge queue" on 20261117
    Then the command succeeds
    And stdout is the line "docs/decisions/20261117-use-a-merge-queue.md"
    And the file "docs/decisions/20261117-use-a-merge-queue.md" is:
      """
      ---
      id: DEC-20261117-use-a-merge-queue
      kind: decision
      title: 'Use: a merge queue'
      status: draft
      date: 2026-11-17
      ---

      # Use: a merge queue

      ## Context

      ## Decision

      ## Consequences
      """

  Scenario: The created draft passes the check
    Given an initialized vault
    And a Rust source
    When I create the decision "Use a merge queue" on 20261117
    And I run criv check
    Then the command succeeds

  Scenario Outline: Refuse an id that the vault already holds
    Given an initialized vault
    And a decision "Choose Storage" in the file "<file>" with id "DEC-20261117-choose-storage"
    When I create the decision "Choose Storage" on 20261117
    Then the command fails
    And stderr contains "`DEC-20261117-choose-storage` already exists in the vault at `docs/decisions/<file>.md`"
    And the decision files are "<file>.md"

    Examples:
      | file                    |
      | 20261117-choose-storage |
      | 20261118-choose-storage |

  Scenario: Refuse a title without a slug
    Given an initialized vault
    When I create the decision "!!!" on 20261117
    Then the command fails
    And stderr contains "slug"
    And the decision files are ""

  Scenario Outline: Check the id and file name of a decision
    Given an initialized vault
    And a decision "<title>" in the file "<file>" with id "<id>"
    When I run criv check
    Then the command <result>
    And stdout contains "<code>"

    Examples:
      | title           | file                     | id                           | result   | code                |
      | Choose Storage  | 20261117-choose-storage  | DEC-20261117-choose-storage  | succeeds |                     |
      | Choose Storage  | 0007-choose-storage      | ADR-0007                     | fails    | invalid-decision-id |
      | Choose Storage  | 20261117-choose-storage  | ADR-20261117-choose-storage  | fails    | invalid-decision-id |
      | Choose Storage  | 20261131-choose-storage  | DEC-20261131-choose-storage  | fails    | invalid-decision-id |
      | Choose Database | 20261117-choose-storage  | DEC-20261117-choose-storage  | fails    | invalid-decision-id |
      | Choose Storage  | 20261118-choose-storage  | DEC-20261117-choose-storage  | fails    | decision-filename   |
      | Choose Storage  | 0007-choose-storage      | DEC-20261117-choose-storage  | fails    | decision-filename   |
