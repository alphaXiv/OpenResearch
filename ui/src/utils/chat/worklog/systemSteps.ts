import { ltr } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import type { Glyph } from "@/components/chat/glyphs";
import type { ShellInvocation } from "./shell";
import { phrases, plain, RANK, type Step, type StepContext } from "./step";
import { baseName, looseTarget, plainTarget, withoutVariables } from "./stepTargets";

export function systemStep(invocation: ShellInvocation, at: number, context: StepContext): Step | null {
  const { name, args } = invocation;
  const system = (icon: Glyph, rank: number, label: string, progress: string) => plain("command", icon, rank, label, progress);
  switch (name) {
    case "mkdir": {
      const targets = args.filter((arg) => !arg.startsWith("-")).flatMap((arg) => plainTarget(arg) ?? []);
      return targets.length > 0 ? { kind: "command", icon: "folder-plus", rank: RANK.files, phrase: phrases.createdFolder, targets: targets.map((target) => ({ name: baseName(target) })) } : null;
    }
    case "rm":
    case "rmdir":
    case "trash": {
      const targets = args.filter((arg) => !arg.startsWith("-")).flatMap((arg) => plainTarget(arg) ?? []);
      return targets.length > 0 ? { kind: "command", icon: "trash", rank: RANK.files, phrase: phrases.deleted, targets: targets.map((target) => ({ name: baseName(target) })) } : null;
    }
    case "mv":
    case "cp": {
      const paths = args.filter((arg) => !arg.startsWith("-"));
      const source = plainTarget(paths[0]);
      if (!source || paths.length < 2) return null;
      return { kind: "command", icon: name === "mv" ? "move" : "copy", rank: RANK.files, phrase: name === "mv" ? phrases.moved : phrases.copied, targets: [{ name: baseName(source) }] };
    }
    case "curl":
    case "wget":
    case "http":
    case "https":
    case "xh": {
      const url = args.find((arg) => /^https?:\/\//.test(arg) || /^(?:localhost|127\.0\.0\.1)[:/]/.test(arg));
      if (!url) return null;
      const target = withoutVariables(url).replace(/^https?:\/\//, "").replace(/[?#].*$/, "").replace(/\/$/, "");
      return { kind: "web", icon: "globe", rank: RANK.web, phrase: phrases.fetched, targets: [{ name: target }] };
    }
    case "open":
    case "xdg-open": {
      const target = args.find((arg) => !arg.startsWith("-"));
      return target ? system(/^https?:/.test(target) ? "globe" : "external", RANK.web, m.activity_opened_target({ target: ltr(target) }), m.activity_opening_target({ target: ltr(target) })) : null;
    }
    case "ssh": {
      const values = new Set(["-o", "-i", "-p", "-l", "-F", "-J", "-L", "-R", "-D", "-W", "-E", "-b", "-c", "-m", "-O", "-Q", "-S", "-w", "-B", "-I"]);
      let index = 0;
      while (args[index]?.startsWith("-")) index += values.has(args[index]) ? 2 : 1;
      const host = args[index]?.replace(/^.*@/, "");
      if (!host) return null;
      const remote = args.slice(index + 1).join(" ");
      if (!remote) return system("server", RANK.remote, m.activity_connected_to({ host: ltr(host) }), m.activity_connecting_to({ host: ltr(host) }));
      const command = remote.length > 80 ? `${remote.slice(0, 79)}…` : remote;
      return system("server", RANK.remote, m.activity_ran_on_host({ command: ltr(command), host: ltr(host) }), m.activity_running_on_host({ command: ltr(command), host: ltr(host) }));
    }
    case "scp":
    case "rsync": {
      const paths = args.filter((arg) => !arg.startsWith("-"));
      const source = plainTarget(paths[0]);
      return source ? { kind: "command", icon: "copy", rank: RANK.remote, phrase: phrases.copied, targets: [{ name: baseName(source) }] } : null;
    }
    case "sqlite3":
    case "duckdb": {
      const database = args.find((arg) => !arg.startsWith("-"));
      const target = database?.replace(/^file:/, "").replace(/\?.*$/, "");
      return target
        ? { kind: "command", icon: "database", rank: RANK.data, phrase: phrases.queried, targets: [{ name: baseName(target) }] }
        : null;
    }
    case "psql":
    case "mysql":
      return system("database", RANK.data, m.activity_queried_database(), m.activity_querying_database());
    case "ps":
    case "pgrep":
    case "top":
    case "htop":
    case "lsof":
      return system("activity", RANK.info, m.activity_checked_processes(), m.activity_checking_processes());
    case "pkill":
    case "killall": {
      const pattern = args.filter((arg) => !arg.startsWith("-")).at(-1);
      return pattern
        ? { kind: "command", icon: "stop", rank: RANK.stop, phrase: phrases.stopped, targets: [{ name: pattern }] }
        : system("stop", RANK.stop, m.activity_stopped_a_process(), m.activity_stopping_a_process());
    }
    case "kill":
      return system("stop", RANK.stop, m.activity_stopped_a_process(), m.activity_stopping_a_process());
    case "which":
    case "whereis":
    case "type":
    case "command": {
      const target = args.find((arg) => !arg.startsWith("-"));
      return target ? { kind: "command", icon: "info", rank: RANK.info, phrase: phrases.lookedUp, targets: [{ name: target }] } : null;
    }
    case "uname":
    case "sw_vers":
    case "sysctl":
    case "nproc":
    case "hostname":
    case "whoami":
    case "id":
    case "system_profiler":
    case "lscpu":
    case "free":
    case "vm_stat":
    case "uptime":
      return system("cpu", RANK.info, m.activity_checked_system(), m.activity_checking_system());
    case "nvidia-smi":
    case "rocm-smi":
      return system("cpu", RANK.info, m.activity_checked_gpus(), m.activity_checking_gpus());
    case "df":
    case "du":
      return system("disk", RANK.info, m.activity_checked_disk_usage(), m.activity_checking_disk_usage());
    case "env":
    case "printenv":
      return args.length === 0 || args.every((arg) => !arg.includes("="))
        ? system("variable", RANK.info, m.activity_checked_environment(), m.activity_checking_environment())
        : null;
    case "wc": {
      const targets = args.flatMap((arg) => looseTarget(arg, at, context) ?? []);
      return targets.length > 0 ? { kind: "read", icon: "file-text", rank: RANK.read, phrase: phrases.counted, targets } : null;
    }
    default:
      return null;
  }
}
