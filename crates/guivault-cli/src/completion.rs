//! La complétion de `gv` pour bash, zsh et fish (`gv completion <shell>`).
//! Les commandes et leurs options sont écrites ici ; les noms des éléments
//! et des vaults viennent de `gv __complete items|vaults`, qui ne lit que le
//! cache avec la session de la coquille (jamais le réseau, jamais une
//! invite) : sans session, aucun nom n'est proposé.

/// Le script d'un shell, `None` pour un shell inconnu.
pub fn script(shell: &str) -> Option<&'static str> {
    match shell {
        "bash" => Some(BASH),
        "zsh" => Some(ZSH),
        "fish" => Some(FISH),
        _ => None,
    }
}

pub const SHELLS: &[&str] = &["bash", "zsh", "fish"];

const BASH: &str = r#"# gv — complétion bash : source <(gv completion bash)
_gv_names() {
    local n
    while IFS= read -r n; do
        [[ $n == "$cur"* ]] && COMPREPLY+=("$(printf '%q' "$n")")
    done < <(command gv __complete "$1" 2>/dev/null)
}

_gv() {
    local cur=${COMP_WORDS[COMP_CWORD]} prev=${COMP_WORDS[COMP_CWORD-1]} cmd=${COMP_WORDS[1]}
    local types="login note card identity aws api-key account"
    COMPREPLY=()
    if (( COMP_CWORD == 1 )); then
        COMPREPLY=($(compgen -W "login unlock lock logout status sync list get set create delete run ssh attachment aws git-credential recover completion help version" -- "$cur"))
        return
    fi
    # Après `gv ssh` et `gv run … --` : la complétion de la commande lancée.
    local i
    if [[ $cmd == ssh ]]; then
        i=1
    elif [[ $cmd == run ]]; then
        for ((i = 2; i < COMP_CWORD; i++)); do [[ ${COMP_WORDS[i]} == -- ]] && break; done
        if (( i < COMP_CWORD )); then i=$((i + 1)); else i=; fi
    fi
    if [[ -n $i ]]; then
        if declare -F _comp_command_offset >/dev/null; then _comp_command_offset "$i"
        elif declare -F _command_offset >/dev/null; then _command_offset "$i"
        fi
        return
    fi
    case $prev in
        --vault) _gv_names vaults; return ;;
        --type) COMPREPLY=($(compgen -W "$types" -- "$cur")); return ;;
        --env-file|--out|-o|--key-file) COMPREPLY=($(compgen -f -- "$cur")); return ;;
        --server|--email|--value|--length) return ;;
    esac
    if [[ $cur == -* ]]; then
        local opts
        case $cmd in
            login) opts="--server --email" ;;
            unlock) opts="--raw" ;;
            sync) opts="--accept" ;;
            list) opts="--vault --type --json" ;;
            get) opts="--vault -n" ;;
            set) opts="--vault --value --generate --length --no-symbols" ;;
            create) opts="--vault --generate --length --no-symbols" ;;
            delete|rm) opts="--vault --yes" ;;
            run) opts="--env-file --" ;;
            attachment) opts="--vault -o" ;;
            recover) opts="--email --key-file --out --password-stdin" ;;
        esac
        COMPREPLY=($(compgen -W "$opts" -- "$cur"))
        return
    fi
    case $cmd in
        get|set|delete|rm) _gv_names items ;;
        create) (( COMP_CWORD == 2 )) && COMPREPLY=($(compgen -W "$types" -- "$cur")) ;;
        attachment)
            if (( COMP_CWORD == 2 )); then COMPREPLY=($(compgen -W "list get" -- "$cur")); else _gv_names items; fi ;;
        aws)
            if (( COMP_CWORD == 2 )); then COMPREPLY=($(compgen -W "credential-process" -- "$cur")); else _gv_names items; fi ;;
        git-credential) COMPREPLY=($(compgen -W "get store erase" -- "$cur")) ;;
        completion) COMPREPLY=($(compgen -W "bash zsh fish" -- "$cur")) ;;
        recover) COMPREPLY=($(compgen -f -- "$cur")) ;;
    esac
}
complete -F _gv gv
"#;

const ZSH: &str = r#"#compdef gv
# gv — complétion zsh : source <(gv completion zsh), ou ce texte dans un
# fichier `_gv` d'un dossier de $fpath.
_gv_names() {
    local -a names
    names=("${(@f)$(command gv __complete $1 2>/dev/null)}")
    names=(${names:#})
    compadd -a names
}

_gv() {
    local -a cmds types
    cmds=(
        'login:se connecter'
        'unlock:déverrouiller dans cette coquille'
        'lock:fermer la session'
        'logout:se déconnecter et tout effacer'
        'status:compte, session, cache'
        'sync:relire le serveur'
        'list:les éléments'
        'get:un secret sur la sortie'
        'set:écrire un champ'
        'create:créer un élément'
        'delete:envoyer à la corbeille'
        'run:une commande avec les variables gv:// remplacées'
        'ssh:ssh, mot de passe et code 2FA du coffre'
        'attachment:les pièces jointes'
        'aws:credential_process AWS'
        'git-credential:credential helper Git'
        'recover:tout ressortir sans serveur'
        'completion:le script de complétion'
        'help:aide'
    )
    types=(login note card identity aws api-key account)
    if (( CURRENT == 2 )); then
        _describe commande cmds
        return
    fi
    local cmd=$words[2]
    if [[ $cmd == ssh ]]; then
        shift words; (( CURRENT-- )); _normal
        return
    fi
    if [[ $cmd == run ]]; then
        local i=${words[(i)--]}
        if (( i < CURRENT )); then
            shift $i words; (( CURRENT -= i )); _normal
            return
        fi
    fi
    case $words[CURRENT-1] in
        --vault) _gv_names vaults; return ;;
        --type) compadd -a types; return ;;
        --env-file|--out|-o|--key-file) _files; return ;;
        --server|--email|--value|--length) return ;;
    esac
    if [[ $PREFIX == -* ]]; then
        local -a opts
        case $cmd in
            login) opts=(--server --email) ;;
            unlock) opts=(--raw) ;;
            sync) opts=(--accept) ;;
            list) opts=(--vault --type --json) ;;
            get) opts=(--vault -n) ;;
            set) opts=(--vault --value --generate --length --no-symbols) ;;
            create) opts=(--vault --generate --length --no-symbols) ;;
            delete|rm) opts=(--vault --yes) ;;
            run) opts=(--env-file --) ;;
            attachment) opts=(--vault -o) ;;
            recover) opts=(--email --key-file --out --password-stdin) ;;
        esac
        compadd -a opts
        return
    fi
    case $cmd in
        get|set|delete|rm) _gv_names items ;;
        create) (( CURRENT == 3 )) && compadd -a types ;;
        attachment) if (( CURRENT == 3 )); then compadd list get; else _gv_names items; fi ;;
        aws) if (( CURRENT == 3 )); then compadd credential-process; else _gv_names items; fi ;;
        git-credential) compadd get store erase ;;
        completion) compadd bash zsh fish ;;
        recover) _files ;;
    esac
}

if [[ $zsh_eval_context[-1] == loadautofunc ]]; then
    _gv "$@"
else
    compdef _gv gv
fi
"#;

const FISH: &str = r#"# gv — complétion fish : gv completion fish > ~/.config/fish/completions/gv.fish
# (là, elle remplace celle que fish livre pour un autre gv, GhostView).
set -l __gv_cmds login unlock lock logout status sync list get set create delete rm run ssh attachment aws git-credential recover completion help version
complete -c gv -f
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a login -d 'se connecter'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a unlock -d 'déverrouiller dans cette coquille'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a lock -d 'fermer la session'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a logout -d 'se déconnecter et tout effacer'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a status -d 'compte, session, cache'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a sync -d 'relire le serveur'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a list -d 'les éléments'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a get -d 'un secret sur la sortie'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a set -d 'écrire un champ'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a create -d 'créer un élément'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a delete -d 'envoyer à la corbeille'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a run -d 'une commande avec les variables gv:// remplacées'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a ssh -d 'ssh, mot de passe et code 2FA du coffre'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a attachment -d 'les pièces jointes'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a aws -d 'credential_process AWS'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a git-credential -d 'credential helper Git'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a recover -d 'tout ressortir sans serveur'
complete -c gv -n "not __fish_seen_subcommand_from $__gv_cmds" -a completion -d 'le script de complétion'

complete -c gv -n "__fish_seen_subcommand_from get set delete rm" -a "(command gv __complete items 2>/dev/null)"
complete -c gv -n "__fish_seen_subcommand_from list get set create delete rm attachment" -l vault -x -a "(command gv __complete vaults 2>/dev/null)"
complete -c gv -n "__fish_seen_subcommand_from list" -l type -x -a 'login note card identity aws api-key account'
complete -c gv -n "__fish_seen_subcommand_from list" -l json
complete -c gv -n "__fish_seen_subcommand_from get" -s n
complete -c gv -n "__fish_seen_subcommand_from set" -l value -x
complete -c gv -n "__fish_seen_subcommand_from set create" -l generate
complete -c gv -n "__fish_seen_subcommand_from set create" -l length -x
complete -c gv -n "__fish_seen_subcommand_from set create" -l no-symbols
complete -c gv -n "__fish_seen_subcommand_from create; and __fish_is_nth_token 2" -a 'login note card identity aws api-key account'
complete -c gv -n "__fish_seen_subcommand_from delete rm" -l yes
complete -c gv -n "__fish_seen_subcommand_from login" -l server -x
complete -c gv -n "__fish_seen_subcommand_from login" -l email -x
complete -c gv -n "__fish_seen_subcommand_from unlock" -l raw
complete -c gv -n "__fish_seen_subcommand_from sync" -l accept
complete -c gv -n "__fish_seen_subcommand_from run" -l env-file -r -F
complete -c gv -n "__fish_seen_subcommand_from attachment; and __fish_is_nth_token 2" -a 'list get'
complete -c gv -n "__fish_seen_subcommand_from attachment; and not __fish_is_nth_token 2" -a "(command gv __complete items 2>/dev/null)"
complete -c gv -n "__fish_seen_subcommand_from attachment" -s o -r -F
complete -c gv -n "__fish_seen_subcommand_from aws; and __fish_is_nth_token 2" -a credential-process
complete -c gv -n "__fish_seen_subcommand_from aws; and not __fish_is_nth_token 2" -a "(command gv __complete items 2>/dev/null)"
complete -c gv -n "__fish_seen_subcommand_from git-credential" -a 'get store erase'
complete -c gv -n "__fish_seen_subcommand_from completion" -a 'bash zsh fish'
complete -c gv -n "__fish_seen_subcommand_from recover" -F
complete -c gv -n "__fish_seen_subcommand_from recover" -l email -x
complete -c gv -n "__fish_seen_subcommand_from recover" -l out -r -F
complete -c gv -n "__fish_seen_subcommand_from recover" -l key-file -r -F
complete -c gv -n "__fish_seen_subcommand_from recover" -l password-stdin
complete -c gv -n "__fish_seen_subcommand_from ssh" -a "(__fish_complete_subcommand)"
"#;
