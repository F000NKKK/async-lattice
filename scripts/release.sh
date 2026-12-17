#!/usr/bin/env bash
# Prepare and publish a synchronized Async Lattice workspace release.
# Use --publish-all --patch|--minor|--major for a new release, or
# --publish-all --no-bump to resume an exact committed partial publication.
# --dry-run is read-only. --no-publish prepares a local release commit.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WS="$(cd "$SCRIPT_DIR/.." && pwd)"
CRATE_PREFIX="async-lattice-"
CRATES_IO_USER_AGENT="release.sh (async-lattice; https://github.com/F000NKKK/async-lattice)"

# ── Цвета ─────────────────────────────────────────────────────────────────────
RED='\033[0;31m'; GREEN='\033[0;32m'; YELLOW='\033[1;33m'
CYAN='\033[0;36m'; BOLD='\033[1m'; RESET='\033[0m'

info()    { echo -e "${CYAN}[release]${RESET} $*"; }
ok()      { echo -e "${GREEN}[ok]${RESET} $*"; }
warn()    { echo -e "${YELLOW}[warn]${RESET} $*"; }
die()     { echo -e "${RED}[error]${RESET} $*" >&2; exit 1; }
dryrun()  { echo -e "${YELLOW}[dry-run]${RESET} $*"; }

# ── Аргументы ─────────────────────────────────────────────────────────────────
usage() {
    echo -e "${BOLD}Использование:${RESET} $0 <crate-name> [--patch|--minor|--major] [--dry-run] [--no-publish] [--no-cascade] [--no-check-ver] [--no-gh-release]"
    echo -e "           $0 --publish-all [--patch|--minor|--major] [--dry-run] [--no-publish] [--no-check-ver] [--no-gh-release]"
    echo ""
    echo "  --patch          0.5.0 → 0.5.1  (ссылки не меняются — semver совместимость)"
    echo "  --minor          0.5.0 → 0.6.0  (обновить все пакеты и документацию)"
    echo "  --major          0.5.0 → 1.0.0  (обновить все пакеты и документацию)"
    echo "  (без бампа)      не менять version — опубликовать план как есть, что ещё не на crates.io"
    echo "  --no-bump        то же самое явно (алиас «без бампа»)"
    echo "  --dry-run        только показать, что изменится"
    echo "  --no-publish     сбампить и обновить ссылки без публикации"
    echo "  --no-cascade     не трогать зависимые крейты"
    echo "  --no-check-ver   не проверять crates.io — бампать/публиковать вслепую"
    echo "  --no-gh-release  не создавать git-теги и GitHub-релизы после публикации"
    echo "  --skip-checks    не гонять preflight (fmt/clippy/test/doc/semver-checks)"
    echo "  --publish-all    заменяет <crate-name>: план — все крейты воркспейса, топологически"
    exit 1
}

CRATE=""
BUMP=""
DRY_RUN=false
NO_PUBLISH=false
PUBLISH_ALL=false
NO_BUMP=false
NO_CHECK_VER=false
NO_GH_RELEASE=false
SKIP_CHECKS=false
CASCADE=true

for arg in "$@"; do
    case "$arg" in
        --patch|--minor|--major) BUMP="$arg" ;;
        --dry-run)      DRY_RUN=true ;;
        --no-publish)   NO_PUBLISH=true ;;
        --publish-all)  PUBLISH_ALL=true ;;
        --no-bump)      NO_BUMP=true ;;
        --no-check-ver) NO_CHECK_VER=true ;;
        --no-cascade)   CASCADE=false ;;
        --no-gh-release) NO_GH_RELEASE=true ;;
        --skip-checks)  SKIP_CHECKS=true ;;
        --*) die "Неизвестный флаг: $arg"; ;;
        *)
            if [[ -z "$CRATE" ]]; then CRATE="$arg"
            else die "Лишний аргумент: $arg"; fi
            ;;
    esac
done

if $PUBLISH_ALL; then
    [[ -n "$CRATE" ]] && die "--publish-all нельзя сочетать с именем крейта ($CRATE)"
else
    [[ -z "$CRATE" ]] && { echo "Не указано имя крейта (или используйте --publish-all)."; usage; }
fi
$NO_BUMP && BUMP=""
[[ "$BUMP" == "--patch" ]] && CASCADE=false

# A workspace bump is one synchronized release. A legacy single-crate
# invocation can still retry publication, but cannot create divergent versions.
if [[ -n "$BUMP" ]] && ! $PUBLISH_ALL; then
    die "Use --publish-all with a version bump"
fi
LOCKED=()
if [[ -z "$BUMP" ]]; then
    LOCKED=(--locked)
fi
if $PUBLISH_ALL; then
    [[ -z "$(git -C "$WS" status --porcelain)" ]] ||
        die "Workspace release requires a clean checkout"
fi

crate_toml() { echo "$WS/crates/$1/Cargo.toml"; }

crate_version() {
    grep -m1 '^version *= *"' "$(crate_toml "$1")" | sed 's/.*"\([^"]*\)".*/\1/'
}

$PUBLISH_ALL || { [[ -f "$(crate_toml "$CRATE")" ]] || die "Крейт не найден: $(crate_toml "$CRATE")"; }

# ── crates.io: опубликована ли данная версия? ─────────────────────────────────
crate_is_published() {
    local crate="$1" ver="$2" code
    code="$(curl -sS -o /dev/null -w '%{http_code}' \
        -A "$CRATES_IO_USER_AGENT" \
        "https://crates.io/api/v1/crates/${crate}/${ver}")" ||
        die "Registry request failed: $crate $ver"
    case "$code" in
        200) return 0 ;;
        404) return 1 ;;
        *) die "Registry returned HTTP $code for $crate $ver" ;;
    esac
}

# ── Preflight ────────────────────────────────────────────────────────────────
# Вызывается после бампа и обновления Cargo.lock. fmt/clippy/test/doc — блок
# (die), т.к. незачем публиковать то, что не проходит уже то же самое, что
# гоняет CI; semver-checks — мягкий (warn), т.к. на крейте без стабильного
# публичного API ещё он может ложно шуметь.
# $1: список крейтов из плана (для semver-checks), через пробел.
run_preflight() {
    local plan="$1"

    if $SKIP_CHECKS; then
        warn "--skip-checks: пропускаю preflight (fmt/clippy/test/doc/semver-checks)"
        return 0
    fi

    info "Preflight: cargo fmt --check ..."
    (cd "$WS" && cargo fmt --all -- --check) \
        || die "cargo fmt --check провалился — прогони 'cargo fmt' и закоммить"

    if $PUBLISH_ALL; then
        info "Preflight: architecture, default clippy and foundation packages ..."
        (cd "$WS" && python3 scripts/check_architecture.py --self-test &&
            python3 scripts/check_architecture.py &&
            cargo clippy --locked --workspace --all-targets -- -D warnings &&
            python3 scripts/check_packages.py) ||
            die "Workspace release preflight failed"
    fi

    info "Preflight: cargo clippy --workspace --all-targets --all-features ..."
    cargo clippy "${LOCKED[@]}" --manifest-path "$WS/Cargo.toml" --workspace --all-targets --all-features --quiet -- -D warnings \
        || die "cargo clippy нашёл проблемы"

    info "Preflight: cargo test --workspace --all-features ..."
    cargo test "${LOCKED[@]}" --manifest-path "$WS/Cargo.toml" --workspace --all-features --quiet \
        || die "cargo test провалился"

    for feature_args in \
        "--no-default-features" \
        "--no-default-features --features test-support" \
        "--all-features"; do
        info "Preflight: strict rustdoc async-lattice $feature_args ..."
        RUSTDOCFLAGS="-D warnings" cargo doc "${LOCKED[@]}" --manifest-path "$WS/Cargo.toml" --no-deps \
            -p async-lattice $feature_args --quiet \
            || die "strict rustdoc ($feature_args) провалился"
    done

    if $PUBLISH_ALL; then
        info "Preflight: build and verify all workspace archives ..."
        cargo package "${LOCKED[@]}" --manifest-path "$WS/Cargo.toml" --workspace --all-features --allow-dirty --quiet \
            || die "Workspace archives failed packaging or verification"
        (cd "$WS" && python3 scripts/check_readme_examples.py --packaged) \
            || die "Packaged consumer smoke test failed"
    else
        info "Preflight: cargo package --workspace --allow-dirty --list ..."
        cargo package "${LOCKED[@]}" --manifest-path "$WS/Cargo.toml" --workspace --allow-dirty --list --quiet \
            || die "cargo package провалился"
    fi

    info "Preflight: release automation regression ..."
    bash "$WS/scripts/test_gh_release.sh" \
        || die "release automation regression провалился"

    if command -v cargo-semver-checks >/dev/null 2>&1; then
        info "Preflight: cargo semver-checks (по крейтам из плана) ..."
        for c in $plan; do
            if ! cargo semver-checks check-release -p "$c" --manifest-path "$WS/Cargo.toml" 2>&1 | tail -25; then
                warn "$c: semver-checks нашёл потенциально breaking изменения — если это не --major, проверь вручную"
            fi
        done
    else
        warn "cargo-semver-checks не установлен — пропускаю (cargo install cargo-semver-checks)"
    fi

    ok "Preflight пройден."
}

# ── Публикация с ретраями ─────────────────────────────────────────────────────
publish_with_retry() {
    local crate="$1" ver="$2"
    local attempt=0 max=4 out rc
    while true; do
        attempt=$((attempt + 1))
        info "Публикую $crate v$ver на crates.io (попытка $attempt/$max)..."
        set +e
        out=$(cargo publish "${LOCKED[@]}" --registry crates-io -p "$crate" --manifest-path "$WS/Cargo.toml" 2>&1); rc=$?
        set -e
        if [[ $rc -eq 0 ]]; then
            ok "Опубликовано: $crate v$ver"
            return 0
        fi
        if echo "$out" | grep -qiE "already uploaded|already exists on crates.io"; then
            warn "$crate v$ver уже на crates.io — пропускаю"
            return 0
        fi
        if [[ $attempt -ge $max ]]; then
            echo "$out" | tail -40
            die "Публикация $crate v$ver не удалась после $max попыток"
        fi
        echo "$out" | tail -5
        warn "Не удалось (rc=$rc) — ретрай через 5 сек..."
        sleep 5
    done
}

# ── Функция замены версии-ссылки в файле ──────────────────────────────────────
# Заменяет версию в ссылке на $dep на $new, вне зависимости от того, что там
# было раньше. НЕ матчим на $old: patch-бампы намеренно не трогают корневой
# Cargo.toml (semver-совместимо), поэтому к моменту minor/major-бампа версия
# в корне почти всегда уже отстала от текущей версии крейта — точное
# совпадение по старой версии там ловить нельзя, иначе замена молча не
# сработает (см. CHANGELOG: baг с dns-lattice-backend-darwin).
update_ref() {
    local dep="$1" file="$2" new="$3"
    sed -i -E "s|(${dep}[[:space:]]*=[[:space:]]*\")[^\"]*|\1${new}|g" "$file"
    sed -i -E "s|(${dep}[[:space:]]*=[[:space:]]*\{[^}]*version[[:space:]]*=[[:space:]]*\")[^\"]*|\1${new}|g" "$file"
}

# ── Решение по одному крейту: новая версия + публиковать или пропустить ───────
resolve_crate_action() {
    local crate="$1" bump="$2"
    local toml; toml="$(crate_toml "$crate")"
    local current; current="$(crate_version "$crate")"
    [[ -n "$current" ]] || die "Не удалось прочитать version из $toml"

    if [[ -z "$bump" ]]; then
        if $NO_CHECK_VER; then
            echo "$current publish"
            return 0
        fi
        info "Проверяю crates.io: $crate v$current ..." >&2
        if crate_is_published "$crate" "$current"; then
            warn "  $crate v$current уже опубликован — пропускаю" >&2
            echo "$current skip"
        else
            ok "  $crate v$current ещё не опубликован — публикую как есть" >&2
            echo "$current publish"
        fi
        return 0
    fi

    local maj min pat
    IFS='.' read -r maj min pat <<< "$current"

    case "$bump" in
        --major) maj=$((maj + 1)); min=0; pat=0 ;;
        --minor) min=$((min + 1)); pat=0 ;;
        --patch) pat=$((pat + 1)) ;;
    esac
    local new_version="$maj.$min.$pat"
    if $DRY_RUN; then
        dryrun "$crate: $current → $new_version" >&2
    else
        awk -v old="$current" -v new="$new_version" '
            /^\[/{in_pkg=0}
            /^\[package\]/{in_pkg=1}
            in_pkg && /^version *=/ && !done {
                sub(old, new); done=1
            }
            {print}
        ' "$toml" > "$toml.tmp" && mv "$toml.tmp" "$toml"
        ok "$crate: $current → $new_version" >&2
    fi

    local root_toml="$WS/Cargo.toml"
    if ! $DRY_RUN && grep -qE "^${crate}[[:space:]]*=" "$root_toml"; then
        update_ref "$crate" "$root_toml" "$new_version"
    fi

    echo "$new_version publish"
}

# ── Порядок публикации ─────────────────────────────────────────────────────────
# Печатает "<crate> <crate> ..." топологически (зависимости раньше зависящих).
# root="" → весь воркспейс (--publish-all); root=<crate> → сам корень + все
# транзитивные зависящие от него (обычный каскад).
resolve_order() {
    local root="$1"
    local prefix_re="^${CRATE_PREFIX}[a-z0-9_-]+"
    local names=() dep_lines=()

    for toml in "$WS"/crates/*/Cargo.toml; do
        local name
        name="$(grep -m1 '^name *= *"' "$toml" | sed 's/.*"\([^"]*\)".*/\1/')"
        [[ -n "$name" ]] || continue
        names+=("$name")
        # Только секция [dependencies] и [target.*.dependencies], до
        # следующего заголовка секции.
        local deps
        deps="$(awk '/^\[.*dependencies\]/{f=1;next} /^\[/{f=0} f' "$toml" \
            | { grep -oE "$prefix_re" || test "$?" -eq 1; } | sort -u | tr '\n' ' ')"
        dep_lines+=("$name:$deps")
    done

    declare -A DEPS
    for line in "${dep_lines[@]}"; do
        local name="${line%%:*}" deps="${line#*:}"
        DEPS["$name"]="$deps"
    done

    local -a sel=()
    if [[ -n "$root" ]]; then
        [[ -n "${DEPS[$root]+x}" ]] || die "crate $root not found in workspace"
        local -A dependents=()
        local changed=true
        while $changed; do
            changed=false
            for name in "${names[@]}"; do
                [[ "$name" == "$root" || -n "${dependents[$name]+x}" ]] && continue
                if [[ " ${DEPS[$name]} " == *" $root "* ]]; then
                    dependents["$name"]=1
                    changed=true
                    continue
                fi
                for d in ${DEPS[$name]}; do
                    if [[ -n "${dependents[$d]+x}" ]]; then
                        dependents["$name"]=1
                        changed=true
                        break
                    fi
                done
            done
        done
        sel=("$root" "${!dependents[@]}")
    else
        sel=("${names[@]}")
    fi

    # Топологическая сортировка внутри sel
    local -A in_sel=() placed=()
    for c in "${sel[@]}"; do in_sel["$c"]=1; done
    local order=()
    while [[ ${#placed[@]} -lt ${#sel[@]} ]]; do
        local progressed=false
        for c in $(printf '%s\n' "${sel[@]}" | sort); do
            [[ -n "${placed[$c]+x}" ]] && continue
            local ready=true
            for d in ${DEPS[$c]:-}; do
                [[ -n "${in_sel[$d]+x}" && -z "${placed[$d]+x}" ]] && { ready=false; break; }
            done
            if $ready; then
                order+=("$c")
                placed["$c"]=1
                progressed=true
                break
            fi
        done
        if ! $progressed; then
            die "Dependency cycle in release plan"
        fi
    done
    echo "${order[*]}"
}

# ── Составляем план ───────────────────────────────────────────────────────────
if $PUBLISH_ALL; then
    PLAN="$(resolve_order "")" || die "не удалось построить план для --publish-all"
elif $CASCADE; then
    PLAN="$(resolve_order "$CRATE")" || die "не удалось построить каскад"
else
    PLAN="$CRATE"
fi

echo ""
if $PUBLISH_ALL; then
    echo -e "${BOLD}Режим:${RESET}    --publish-all (весь воркспейс)"
else
    echo -e "${BOLD}Крейт:${RESET}    $CRATE"
fi
if [[ -z "$BUMP" ]]; then
    echo -e "${BOLD}Бамп:${RESET}     нет (публикуем то, чего ещё нет на crates.io)"
else
    echo -e "${BOLD}Бамп:${RESET}     $BUMP"
fi
if $PUBLISH_ALL || [[ "$PLAN" != "$CRATE" ]]; then
    echo -e "${BOLD}Порядок:${RESET}  $PLAN"
fi
echo ""

workspace_version=""
next_version=""
if $PUBLISH_ALL; then
    workspace_version="$(crate_version async-lattice)"
    [[ "$workspace_version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "Invalid workspace version"
    for c in $PLAN; do
        [[ "$(crate_version "$c")" == "$workspace_version" ]] || die "Workspace release versions differ: $c"
        if [[ -n "$BUMP" ]] && ! $NO_CHECK_VER; then
            crate_is_published "$c" "$workspace_version" ||
                die "$c $workspace_version is unpublished; resume with --publish-all --no-bump"
        fi
    done
    if [[ -n "$BUMP" ]]; then
        IFS=. read -r major minor patch <<< "$workspace_version"
        case "$BUMP" in
            --major) next_version="$((major+1)).0.0" ;;
            --minor) next_version="$major.$((minor+1)).0" ;;
            --patch) next_version="$major.$minor.$((patch+1))" ;;
        esac
        python3 "$SCRIPT_DIR/release_docs.py" "$workspace_version" "$next_version" --check
    fi
fi
if ! $NO_PUBLISH && ! $DRY_RUN && ! $NO_GH_RELEASE; then
    command -v gh >/dev/null || die "GitHub CLI is required; or pass --no-gh-release"
    gh auth status --hostname github.com || die "GitHub CLI has no authenticated account"
fi

# ── Шаг 1: решаем версию/бамп для каждого крейта, в порядке зависимостей ─────
declare -A ORIGINAL_VERSIONS
declare -A NEW_VERSIONS
declare -A SHOULD_PUBLISH
for c in $PLAN; do
    ORIGINAL_VERSIONS[$c]="$(crate_version "$c")"
    if $PUBLISH_ALL || [[ "$c" == "$CRATE" ]]; then
        crate_bump="$BUMP"
    else
        crate_bump=""
        [[ -n "$BUMP" ]] && crate_bump="--minor"
    fi
    result="$(resolve_crate_action "$c" "$crate_bump")"
    read -r ver action <<< "$result"
    NEW_VERSIONS[$c]="$ver"
    SHOULD_PUBLISH[$c]="$action"
done

if [[ -n "$next_version" ]] && ! $DRY_RUN; then
    for c in $PLAN; do
        [[ "${NEW_VERSIONS[$c]}" == "$next_version" ]] || die "Inconsistent target version: $c"
    done
    python3 "$SCRIPT_DIR/release_docs.py" "$workspace_version" "$next_version"
fi

# ── Шаг 2: один общий check по воркспейсу ────────────────────────────────────
echo ""
info "cargo check --workspace ..."
if $DRY_RUN; then
    dryrun "cargo check --workspace (пропущено)"
else
    cargo check "${LOCKED[@]}" --workspace --manifest-path "$WS/Cargo.toml" 2>&1 | tail -3
    LOCKED=(--locked)
    run_preflight "$PLAN"
    ok "check пройден"
fi

# ── Шаг 2.5: коммитим бампы версий ────────────────────────────────────────────
BUMPED=()
for c in $PLAN; do
    [[ "${ORIGINAL_VERSIONS[$c]}" != "${NEW_VERSIONS[$c]}" ]] && BUMPED+=("$c v${NEW_VERSIONS[$c]}")
done

echo ""
if $DRY_RUN; then
    dryrun "git commit (пропущено)"
elif [[ ${#BUMPED[@]} -eq 0 ]]; then
    info "Версии не менялись — коммитить нечего."
elif git -C "$WS" diff --quiet -- Cargo.toml 'crates/*/Cargo.toml'; then
    warn "Версии изменились в памяти скрипта, но diff по Cargo.toml пуст — пропускаю коммит."
else
    info "Коммичу бамп версий (${#BUMPED[@]})..."
    git -C "$WS" add -- Cargo.toml Cargo.lock README.md README.ru.md CHANGELOG.md \
        crates/*/Cargo.toml crates/*/README.md
    if [[ ${#BUMPED[@]} -eq 1 ]]; then
        git -C "$WS" commit -q -m "chore(release): bump ${BUMPED[0]}"
    else
        {
            echo "chore(release): bump ${#BUMPED[@]} crate versions"
            echo ""
            for b in "${BUMPED[@]}"; do echo "- $b"; done
        } | git -C "$WS" commit -q -F -
    fi
    ok "Закоммичено: $(git -C "$WS" rev-parse --short HEAD)"
fi

# ── Шаг 3: публикация цепочки ─────────────────────────────────────────────────
echo ""
if $PUBLISH_ALL && ! $DRY_RUN; then
    [[ -z "$(git -C "$WS" status --porcelain)" ]] ||
        die "Workspace changed during preflight"
fi
if $NO_PUBLISH; then
    warn "--no-publish: пропускаю cargo publish"
elif $DRY_RUN; then
    for c in $PLAN; do
        if [[ "${SHOULD_PUBLISH[$c]}" == "publish" ]]; then
            dryrun "cargo publish -p $c   # v${NEW_VERSIONS[$c]}"
        else
            dryrun "cargo publish -p $c   # v${NEW_VERSIONS[$c]} — уже опубликован, пропуск"
        fi
    done
else
    if $PUBLISH_ALL && ! $NO_GH_RELEASE; then
        [[ "$(git -C "$WS" branch --show-current)" == main ]] || die "Publish from main"
        git -C "$WS" push origin HEAD:refs/heads/main
    fi
    for c in $PLAN; do
        if [[ "${SHOULD_PUBLISH[$c]}" == "publish" ]]; then
            publish_with_retry "$c" "${NEW_VERSIONS[$c]}"
        else
            warn "$c v${NEW_VERSIONS[$c]} уже опубликован — пропускаю"
        fi
    done
fi

# ── Шаг 4: git-теги + GitHub-релизы для опубликованного ──────────────────────
echo ""
if $NO_GH_RELEASE; then
    warn "--no-gh-release: пропускаю git-теги/GitHub-релизы"
elif $NO_PUBLISH || $DRY_RUN; then
    info "Пропускаю git-теги/GitHub-релизы (--no-publish/--dry-run)"
elif ! command -v gh >/dev/null 2>&1; then
    warn "gh (GitHub CLI) не найден — пропускаю. Запусти ./scripts/gh_release.sh отдельно."
else
    info "Создаю git-тег и релиз после проверки crates.io ..."
    "$SCRIPT_DIR/gh_release.sh" || die "Публикация на crates.io завершилась, но тег/релиз не подтверждены. Повтори --publish-all --no-bump."
    ok "Тег и релиз готовы."
fi

# ── Итог ──────────────────────────────────────────────────────────────────────
echo ""
if $DRY_RUN; then
    echo -e "${YELLOW}[dry-run]${RESET} Ничего не изменено. Убери --dry-run для реального запуска."
else
    echo -e "${GREEN}${BOLD}Готово!${RESET}"
    for c in $PLAN; do
        echo -e "  $c → ${NEW_VERSIONS[$c]}  https://crates.io/crates/$c/${NEW_VERSIONS[$c]}"
    done
fi
echo ""
