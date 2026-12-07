# Mini base row budgets, version 1

Mini registration and materialization now record `base_row_budget` in the
home registry entry and the mini identity. Readers in this version default a
missing field to 10,000, so existing entries retain their original bound.
Older binaries that reject unknown registry fields cannot read new entries.
Upgrade the home and local mini tools together before creating new minis.

Native Rust callers constructing `MiniForkRequest` or `MaterializeSpec` must
supply `base_row_budget`. Use `DEFAULT_BASE_ROW_BUDGET` to preserve the former
10,000-row limit. The existing `member_journal` and `live_digest` helpers keep
that default; their `_with_budget` variants accept an explicit bound.

The CLI adds `--base-row-budget` and the protected owner map adds the optional
`base_row_budget` key. The flag overrides configuration. The bound remains per
member, includes equality, and counts transaction-visible assertions rather
than retracted history. Exact writable/reference graph selection and existing
catalog ownership checks remain in force.

Before upgrading, preserve home and mini backups and any outstanding local
proposals. Verify configured-bound refusal, materialization and a merge in a
disposable store. Source acceptance covers those controls, legacy entry decoding
and retracted-history counting; it does not establish production performance.

To roll back execution, stop creating or merging new-format minis and preserve
their proposals. Older tools cannot consume their entries. Keep a compatible
reader or use a separately admitted pre-upgrade restore with its explicit
post-backup data-loss limit. Do not strip the recorded budget from an entry or
replay a merge whose outcome is uncertain; reconcile its existing receipt first.
Release and deployment remain separate managed actions.
