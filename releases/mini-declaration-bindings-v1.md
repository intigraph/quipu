# Mini declaration bindings, format v1

This integrity correction changes admission for existing mini files. Fresh
minis bind carried transaction declarations at write time and verify them at
merge. Home receipt format and applier identity are unchanged.

Minis created before declaration binding support refuse merge with exit 43 and
`declaration-binding-missing`. Opening an old mini with a newer writer does not
backfill or endorse its existing declarations. Unsupported binding versions
also refuse. A declaration mismatch refuses with
`declaration-binding-mismatch`. Neither refusal writes a home transaction or
receipt.

Before upgrading, preserve proposed local changes and a backup of the old mini.
After upgrading, create a fresh mini from home and reapply the proposed changes
through its normal write path. Verify the new mini's changes and merge result
before retiring the preserved copy. Do not copy declaration rows or rewrite
binding metadata to migrate an old mini.

Rolling back to a release without this check removes declaration verification;
keep affected merges paused until a verified producer is available. Do not
replay a merge whose home outcome is uncertain: use its existing receipt lookup.

A release containing this correction is required before downstream release pins
can adopt the new admission behavior. Release publication and downstream pin
updates follow their normal managed paths.
