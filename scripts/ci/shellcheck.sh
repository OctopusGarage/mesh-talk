#!/usr/bin/env bash
set -euo pipefail

# Use the same tracked scripts for local health and CI, including extensionless hooks.
git ls-files -z -- '*.sh' 'hooks/*' | xargs -0 shellcheck --severity=warning --
