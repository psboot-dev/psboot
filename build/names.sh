# shellcheck shell=sh
# For the scripts beside it, which source it. long <NAME>...: each build variable under its one name, PSBOOT_<NAME>
# (BUILD's is PSBOOT_BUILD_ID, SETS's PSBOOT_SETS_DIR, as psboot-build's). 0.1's short names work until 0.3: one given
# alone is exported as the long one, and said.
long() {
    for n; do
        case "$n" in
        BUILD) l=PSBOOT_BUILD_ID ;;
        SETS) l=PSBOOT_SETS_DIR ;;
        *) l=PSBOOT_$n ;;
        esac
        if eval "[ -z \"\${$l+x}\" ] && [ -n \"\${$n+x}\" ]"; then
            eval "export $l=\"\$$n\""
            echo "$n= works until 0.3: use $l=" >&2
        fi
        unset "$n"
    done
}
