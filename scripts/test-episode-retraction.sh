#!/usr/bin/env bash
# Execute the published preflight and mutation block with a local curl stub.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
awk '/^### Runbook/ {runbook=1}
     runbook && /^```bash/ {copy=1; next}
     copy && /^```/ {exit}
     copy' docs/design/episode-retraction.md > "$work/runbook"
cd "$work"

curl() {
  case "$*" in
    */transactions*)
      case "$scenario" in
        tx-error) return 22 ;;
        tx-empty) echo '{"transactions":[]}' ;;
        *)
          jq -n --arg scenario "$scenario" '{
            transactions: (["deploy","confidence","final"] |
              map(select(. != "final" or $scenario != "tx-missing") |
                {source: ("episode:goldblum-" + . + "-verify-032")}))
          }' ;;
      esac ;;
    */query*)
      if [[ $* == *episode_goldblum-final-verify-032* ]]; then
        case "$scenario" in
          query-error) echo '{"boolean":true}'; return 22 ;;
          query-empty) return 0 ;;
          query-false) echo '{"boolean":false}'; return 0 ;;
          query-invalid) echo 'invalid'; return 0 ;;
        esac
      fi
      echo '{"boolean":true}' ;;
    */episode/retract*)
      echo "$*" >> calls
      echo '{"retracted":1,"graphs":[{"graph":"urn:quipu:graph:root"}]}' ;;
    *) return 1 ;;
  esac
}
export -f curl
export scenario
for scenario in unconfirmed tx-error tx-empty tx-missing query-error query-empty query-false query-invalid success; do
  mkdir "$scenario"
  (
    cd "$scenario"
    args=(--confirmed-root-only)
    if [[ $scenario == unconfirmed ]]; then args=(); fi
    status=0
    bash ../runbook "${args[@]}" >output 2>errors || status=$?
    if [[ $scenario == success ]]; then
      [[ $status == 0 && $(wc -l < calls) == 3 ]]
      for target in deploy confidence final; do
        grep -q "goldblum-$target-verify-032" calls
      done
    elif [[ $status == 0 || -s calls ]]; then
      echo "Unsafe preflight for $scenario" >&2
      exit 1
    fi
    echo "PASS $scenario"
  )
done
