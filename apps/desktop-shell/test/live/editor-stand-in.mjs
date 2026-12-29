import { chmodSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const LAUNCHER = `#!/bin/sh
here="$(dirname "$0")/.."
read -r mode < "$here/mode"
echo "$mode" >> starts
[ "$mode" = slow ] && /bin/sleep 25
[ "$mode" = fail ] && { /bin/sleep 15; exit 3; }
exec /usr/bin/perl "$here/stand-in.pl" "$@"
`;

const SERVER = `use strict;
use IO::Socket::INET;
my %arg;
$arg{$ARGV[$_]} = $ARGV[$_ + 1] for 0 .. $#ARGV - 1;
my $data = $arg{"--server-data-dir"};
sub put { open(my $out, ">", "$data/$_[0]") or die; print $out $_[1]; close $out }
open(my $in, "<", $arg{"--connection-token-file"}) or die;
my $token = <$in>;
my $page = <<'PAGE';
<!doctype html><html><head><meta charset="utf-8"><title>Stand-in editor</title>
<meta id="vscode-workbench-web-configuration" data-settings="{}">
<style>body{margin:0;background:#1e1e2e;color:#d8d8e8;font:14px -apple-system,sans-serif}
header{padding:8px 12px;background:#313248}textarea{box-sizing:border-box;width:calc(100% - 24px);height:120px;margin:12px;background:#11111b;color:inherit;border:1px solid #585874;font:14px ui-monospace,monospace}</style></head>
<body><header>Stand-in editor</header><textarea autofocus aria-label="File"></textarea>
<script>
const field = document.querySelector("textarea");
const token = new URLSearchParams(location.search).get("tkn");
let sent = Promise.resolve();
const tell = () => {
  sent = sent.then(() => fetch("/typed?tkn=" + token + "&v=" + encodeURIComponent(field.value))).catch(() => {});
};
field.addEventListener("input", tell);
window.addEventListener("focus", () => field.focus());
field.addEventListener("keydown", (event) => {
  if (event.key === "@") window.open("https://pressed.example.invalid/");
});
field.focus();
tell();
const note = (what) => fetch("/probe?tkn=" + token + "&v=" + encodeURIComponent(what)).catch(() => {});
if (PROBE) {
  window.open("https://window.example.invalid/");
  const link = Object.assign(document.createElement("a"), { href: "https://link.example.invalid/", target: "_blank" });
  document.body.append(link);
  link.click();
  field.addEventListener("paste", (event) => note("pasted " + event.clipboardData.getData("text")));
  const command = document.execCommand("paste");
  const read = navigator.clipboard?.readText?.() ?? Promise.reject(new Error("none"));
  const late = new Promise((_, no) => AbortSignal.timeout(3000).addEventListener("abort", () => no(new Error("late"))));
  Promise.race([read, late]).then((text) => "read " + text, () => "refused")
    .then((clipboard) => note("done " + command + " " + clipboard + " " + field.value));
}
</script></body></html>
PAGE
my $server = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $arg{"--port"}, Listen => 32, ReuseAddr => 1) or die;
put("pid", $$);
my $loads = 0;
$SIG{CHLD} = "IGNORE";
while (my $client = $server->accept) {
    my $first = <$client>;
    next unless defined $first;
    while (my $line = <$client>) { last if $line eq "\\r\\n" }
    my ($target) = $first =~ /^GET (\\S+)/;
    my ($type, $body) = ("text/plain", "ok");
    if (defined $target && $target =~ m{^/\\?}) {
        ($type, $body) = ("text/html", $page);
        (my $here = $0) =~ s{[^/]*$}{};
        my $probe = -e "$here/probe" ? "true" : "false";
        $body =~ s/PROBE/$probe/;
        put("loads", ++$loads);
    } elsif (defined $target && $target =~ m{^/typed\\?.*&v=([^ &]*)}) {
        my $value = $1;
        $value =~ s/%([0-9A-Fa-f]{2})/chr hex $1/ge;
        put("typed", $value);
    } elsif (defined $target && $target =~ m{^/probe\\?.*&v=([^ &]*)}) {
        my $value = $1;
        $value =~ s/%([0-9A-Fa-f]{2})/chr hex $1/ge;
        put($value =~ /^done/ ? "probed" : "pasted", $value);
    }
    printf $client "HTTP/1.1 200 OK\\r\\nContent-Type: %s\\r\\nSet-Cookie: vscode-tkn=%s; Path=/\\r\\nContent-Length: %d\\r\\nConnection: close\\r\\n\\r\\n%s",
        $type, $token, length $body, $body;
    close $client;
}
`;

const FILES = Object.freeze([["bin/codium-server", LAUNCHER], ["node", ""], ["out/server-main.js", ""], ["stand-in.pl", SERVER]]);

/** Puts a stand-in editor where the host keeps its pinned build, so the host finds it
 * installed and downloads nothing: a launcher that starts a small page server as the `mode`
 * file says, `fast`, `slow` (25 s) or `fail` (after 15 s). Inputs: the throwaway home and the
 * repository. Output: `build`, its folder, and `mode`, which sets how the next start goes.
 * Each start adds its mode to `starts` in the server's data folder. `probe` sets whether a page
 * loaded from then on tries, with no press, to open links and to read the clipboard. */
export function installStandIn(home, repository) {
  const read = (path) => readFileSync(join(repository, path), "utf8");
  const { version } = JSON.parse(read("apps/host/src/editor/builds.json"));
  const revision = /pub const REVISION: &str = "([a-z0-9]+)";/u.exec(read("apps/host/src/editor/hide.rs"))[1];
  const ide = join(home, "Library/Application Support/CrazyAgent/host/ide");
  const build = join(ide, "build", `${version}-${revision}`);
  for (const folder of ["bin", "out/vs/workbench/contrib/webview/browser/pre"]) {
    mkdirSync(join(build, folder), { recursive: true, mode: 0o700 });
  }
  for (const [name, text] of FILES) writeFileSync(join(build, name), text);
  chmodSync(join(build, "bin/codium-server"), 0o755);
  const mode = (name) => writeFileSync(join(build, "mode"), `${name}\n`);
  mode("fast");
  const probe = (on) => (on ? writeFileSync(join(build, "probe"), "") : rmSync(join(build, "probe")));
  return { ide, build, mode, probe };
}
