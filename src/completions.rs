use clap::ValueEnum;

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum ShellKind {
    Zsh,
    Bash,
    Fish,
}

/// Generate a self-contained shell completion script with dynamic `-P`/`--project` completion
/// backed by `dotplan project --list`.
pub fn render_completion_script(shell: ShellKind) -> &'static str {
    match shell {
        ShellKind::Zsh => ZSH_COMPLETION,
        ShellKind::Bash => BASH_COMPLETION,
        ShellKind::Fish => FISH_COMPLETION,
    }
}

const ZSH_COMPLETION: &str = r#"#compdef dotplan

_dotplan_projects() {
  local -a projects
  local line
  while IFS= read -r line; do
    line="${line#\* }"
    line="${line#  }"
    [[ -n "$line" && "$line" != "(no projects defined)" ]] && projects+=("$line")
  done < <(dotplan project --list 2>/dev/null)
  _describe -t projects 'dotplan project' projects
}

_dotplan() {
  local -a commands
  commands=(
    'init:Initialize config.toml and optionally scaffold plan.txt'
    'done:Append a completed item (* ) under today'\''s date'
    'd:Alias for done'
    'todo:Append an open item (- ) under today'\''s date'
    't:Alias for todo'
    'fix:Resolve an open item (+ ) in place or log a fix'
    'f:Alias for fix'
    'note:Append a freeform note under today'\''s date'
    'n:Alias for note'
    'amend:Replace the text of the most recent entry'
    'undo:Restore plan.txt to the state before the last write'
    'carry:Carry older unfinished (- ) items forward to today'
    'drop:Remove an obsolete open (- ) item'
    'project:Switch, create, list, or rename projects'
    'p:Alias for project'
    'edit:Open plan.txt in $EDITOR'
    'status:Show active project, last update, and open (- ) items'
    's:Alias for status'
    'context:Print a token-efficient session handoff brief for agents & catch-up'
    'ctx:Alias for context'
    'log:Filter recent date blocks for standups or changelogs'
    'l:Alias for log'
    'rss:Export plan.txt as an RSS 2.0 XML feed'
    'card:Export a 16:9 CRT recap card PNG from plan.txt'
    'from-git:Inspect recent Git commits and promote milestones to plan.txt'
    'show:Print plan.txt verbatim or as --json'
    'push:Stage, commit, and push plan.txt via git'
    'doctor:Verify config, plan.txt health, and git remote readiness'
    'completions:Generate shell completion scripts (zsh, bash, fish)'
    'mcp:Run built-in local MCP server over stdio'
    'watch:Watch plan.txt or .plans/ and fire webhooks or commands on new entries'
    'serve:Start read-only post-quantum SSH server'
  )

  _arguments -C \
    '--config[Path to config.toml]:file:_files' \
    '--plan-path[Override path to plan.txt]:file:_files' \
    '(-V --version)'{-V,--version}'[Print version]' \
    '(-h --help)'{-h,--help}'[Print help]' \
    '1:command:->cmd' \
    '*::arg:->args'

  case "$state" in
    cmd)
      _describe -t commands 'dotplan command' commands
      ;;
    args)
      case "${words[1]}" in
        done|d|todo|t|fix|f|note|n)
          _arguments \
            '(-P --project)'{-P,--project}'[Target project subsection]:project:_dotplan_projects' \
            '(-p --push)'{-p,--push}'[Commit and push plan.txt via git]' \
            '*:message:'
          ;;
        carry)
          _arguments \
            '--all[Carry all older open items non-interactively]' \
            '(-P --project)'{-P,--project}'[Filter by project]:project:_dotplan_projects' \
            '(-p --push)'{-p,--push}'[Commit and push plan.txt via git]'
          ;;
        drop)
          _arguments \
            '(-P --project)'{-P,--project}'[Filter by project]:project:_dotplan_projects' \
            '(-p --push)'{-p,--push}'[Commit and push plan.txt via git]' \
            '*:match:'
          ;;
        amend)
          _arguments \
            '(-p --push)'{-p,--push}'[Commit and push plan.txt via git]' \
            '*:message:'
          ;;
        project|p)
          _arguments \
            '--rename[Rename project to new title]:new_title:' \
            '--from[Existing project title to rename]:old_title:_dotplan_projects' \
            '--list[List all known projects]' \
            '(-p --push)'{-p,--push}'[Commit and push plan.txt via git]' \
            '1:project:_dotplan_projects'
          ;;
        log|l|context|ctx)
          _arguments \
            '(-d --days)'{-d,--days}'[Days to include]:days:' \
            '(-P --project)'{-P,--project}'[Filter by project]:project:_dotplan_projects' \
            '--json[Output JSON]'
          ;;
        card)
          _arguments \
            '--date[Date block YYYY-MM-DD]:date:' \
            '(-P --project)'{-P,--project}'[Filter by project]:project:_dotplan_projects' \
            '--theme[CRT phosphor theme]:theme:(green amber ice)' \
            '--handle[Footer SSH handle stamp]:handle:' \
            '--no-crt[Disable CRT scanlines]' \
            '(-o --output)'{-o,--output}'[Output PNG path]:file:_files'
          ;;
        from-git)
          _arguments \
            '--since[Git date spec]:since:' \
            '--limit[Max commits to inspect]:limit:' \
            '--repo[Git repository path]:dir:_files -/' \
            '(-P --project)'{-P,--project}'[Target project]:project:_dotplan_projects' \
            '--fix[Log commits as + fixes]' \
            '--all[Import all matching commits]' \
            '--json[Output commits as JSON]' \
            '(-p --push)'{-p,--push}'[Commit and push plan.txt via git]'
          ;;
        status|s|show|doctor)
          _arguments '--json[Output JSON]'
          ;;
        completions)
          _arguments '1:shell:(zsh bash fish)'
          ;;
        watch)
          _arguments \
            '--source[File or .plans/ dir to watch]:path:_files' \
            '--on[Entry kind filter]:kind:(any done fix todo note)' \
            '(-m --mention)'{-m,--mention}'[Filter by @mention tag]:mention:' \
            '--webhook[POST matching JSON events to URL]:url:' \
            '--exec[Run command on matching events]:cmd:' \
            '--poll-ms[Poll interval in ms]:ms:' \
            '--json[Emit NDJSON to stdout]' \
            '--emit-existing[Emit existing matching entries on startup]'
          ;;
      esac
      ;;
  esac
}

compdef _dotplan dotplan
"#;

const BASH_COMPLETION: &str = r#"_dotplan_projects() {
  dotplan project --list 2>/dev/null | sed -E 's/^(\* |  )//' | grep -v '^(no projects defined)$'
}

_dotplan() {
  local cur prev cmd
  COMPREPLY=()
  cur="${COMP_WORDS[COMP_CWORD]}"
  prev="${COMP_WORDS[COMP_CWORD-1]}"
  cmd="${COMP_WORDS[1]}"

  local commands="init done d todo t fix f note n amend undo carry drop project p edit status s context ctx log l rss card from-git show push doctor completions mcp watch serve"

  if [[ $COMP_CWORD -eq 1 ]]; then
    COMPREPLY=( $(compgen -W "$commands" -- "$cur") )
    return 0
  fi

  if [[ "$prev" == "-P" || "$prev" == "--project" || "$prev" == "--from" ]]; then
    local IFS=$'\n'
    COMPREPLY=( $(compgen -W "$(_dotplan_projects)" -- "$cur") )
    return 0
  fi

  case "$cmd" in
    done|d|todo|t|fix|f|note|n)
      COMPREPLY=( $(compgen -W "-P --project -p --push" -- "$cur") )
      ;;
    carry)
      COMPREPLY=( $(compgen -W "--all -P --project -p --push" -- "$cur") )
      ;;
    drop)
      COMPREPLY=( $(compgen -W "-P --project -p --push" -- "$cur") )
      ;;
    project|p)
      if [[ "$cur" == -* ]]; then
        COMPREPLY=( $(compgen -W "--rename --from --list -p --push" -- "$cur") )
      else
        local IFS=$'\n'
        COMPREPLY=( $(compgen -W "$(_dotplan_projects)" -- "$cur") )
      fi
      ;;
    log|l|context|ctx)
      COMPREPLY=( $(compgen -W "-d --days -P --project --json" -- "$cur") )
      ;;
    card)
      COMPREPLY=( $(compgen -W "--date -P --project --theme --handle --no-crt -o --output" -- "$cur") )
      ;;
    from-git)
      COMPREPLY=( $(compgen -W "--since --limit --repo -P --project --fix --all --json -p --push" -- "$cur") )
      ;;
    status|s|show|doctor)
      COMPREPLY=( $(compgen -W "--json" -- "$cur") )
      ;;
    completions)
      COMPREPLY=( $(compgen -W "zsh bash fish" -- "$cur") )
      ;;
    watch)
      COMPREPLY=( $(compgen -W "--source --on -m --mention --webhook --exec --poll-ms --json --emit-existing" -- "$cur") )
      ;;
    serve)
      COMPREPLY=( $(compgen -W "--listen --source --default-user --poll-secs --host-key --idle-timeout-secs --max-connections" -- "$cur") )
      ;;
  esac
}

complete -F _dotplan dotplan
"#;

const FISH_COMPLETION: &str = r#"function __dotplan_projects
  dotplan project --list 2>/dev/null | string replace -r '^(\* |  )' '' | string match -v '(no projects defined)'
end

set -l cmds init done d todo t fix f note n amend undo carry drop project p edit status s context ctx log l rss card from-git show push doctor completions mcp watch serve

complete -c dotplan -f
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "init" -d "Initialize config.toml and plan.txt"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "done d" -d "Log completed (* ) item"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "todo t" -d "Log open (- ) item"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "fix f" -d "Resolve open item (+ )"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "note n" -d "Log prose note"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "amend" -d "Replace last written entry"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "undo" -d "Restore previous plan.txt"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "carry" -d "Carry older open items to today"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "drop" -d "Remove obsolete open item"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "project p" -d "Switch, list, or rename projects"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "edit" -d "Open plan.txt in \$EDITOR"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "status s" -d "Show active project & open items"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "context ctx" -d "Print session handoff brief for agents"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "log l" -d "Filter recent date blocks"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "rss" -d "Export RSS 2.0 XML feed"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "card" -d "Export 16:9 CRT recap card PNG"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "from-git" -d "Import recent Git commits into plan.txt"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "show" -d "Print plan.txt or --json"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "push" -d "Git add, commit, and push"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "doctor" -d "Check config, plan.txt, and git"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "completions" -d "Generate shell completions"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "mcp" -d "Run local stdio MCP server"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "watch" -d "Watch plan.txt or .plans/ and fire hooks"
complete -c dotplan -n "not __fish_seen_subcommand_from $cmds" -a "serve" -d "Start read-only PQ-SSH server"

complete -c dotplan -n "__fish_seen_subcommand_from done d todo t fix f note n carry drop log l" -s P -l project -xa "(__dotplan_projects)" -d "Target project"
complete -c dotplan -n "__fish_seen_subcommand_from done d todo t fix f note n amend carry drop project p" -s p -l push -d "Commit and push via git"
complete -c dotplan -n "__fish_seen_subcommand_from carry" -l all -d "Carry all older open items"
complete -c dotplan -n "__fish_seen_subcommand_from project p" -xa "(__dotplan_projects)"
complete -c dotplan -n "__fish_seen_subcommand_from project p" -l list -d "List known projects"
complete -c dotplan -n "__fish_seen_subcommand_from project p" -l rename -r -d "Rename project"
complete -c dotplan -n "__fish_seen_subcommand_from project p" -l from -xa "(__dotplan_projects)" -d "Project to rename"
complete -c dotplan -n "__fish_seen_subcommand_from status s log l show doctor" -l json -d "Output JSON"
complete -c dotplan -n "__fish_seen_subcommand_from completions" -xa "zsh bash fish"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_all_shell_completions() {
        assert!(render_completion_script(ShellKind::Zsh).contains("#compdef dotplan"));
        assert!(render_completion_script(ShellKind::Bash).contains("complete -F _dotplan dotplan"));
        assert!(render_completion_script(ShellKind::Fish).contains("__dotplan_projects"));
    }
}
