import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { waitUntil } from "./wait.mjs";

const LAUNCHER = `#!/bin/sh
here="$(dirname "$0")/.."
read -r mode < "$here/mode"
echo "$mode" >> starts
[ "$mode" = slow ] && /bin/sleep 25
[ "$mode" = fail ] && { /bin/sleep 15; exit 3; }
exec /usr/bin/perl "$here/stand-in.pl" "$@"
`;

/** The extension's side of the bridge: it trades the one-time key for a session, takes what the
 * host asks, shows a terminal by reading it once before saying so, and keeps what was asked in
 * \`asked\` and what the terminals printed in \`ran\`. A call left in \`call\` is made for the run,
 * its answer kept in \`told\`, an empty one when the host gave none. Its process id is in
 * \`bridge\`. */
const BRIDGE = `
sub add { open(my $out, ">>", "$data/$_[0]") or die; print $out $_[1]; close $out }
sub call {
  my ($token, $name, $args) = @_;
  my $socket = IO::Socket::UNIX->new(Peer => $ENV{"CRAZYAGENT_IDE_SOCKET"}) or return;
  my $body = JSON::PP->new->canonical->ascii->encode({ name => $name, args => $args });
  print $socket "CAI1\\0", $token, pack("N", length $body), $body;
  my ($head, $reply);
  return unless (read($socket, $head, 4) // 0) == 4;
  my $size = unpack("N", $head);
  return unless (read($socket, $reply, $size) // 0) == $size;
  return JSON::PP->new->decode($reply);
}
sub printed {
  my ($token, $terminal, $from) = @_;
  my $reply = call($token, "ide.terminal_read", { terminal => $terminal, from => $from });
  return $from unless $reply && $reply->{kind} eq "ok";
  add("ran", pack("H*", $reply->{data}{data_hex}));
  return $reply->{data}{next};
}
if ($ENV{"CRAZYAGENT_IDE_SOCKET"} && fork() == 0) {
  my $server_pid = getppid();
  open(my $key, "<", $ENV{"CRAZYAGENT_IDE_CAPABILITY_FILE"}) or exit 0;
  my $traded = call(pack("H64", scalar <$key>), "ide.session", {});
  exit 0 unless $traded && $traded->{kind} eq "ok";
  my $session = pack("H64", $traded->{data}{token});
  put("bridge", $$);
  while (getppid() == $server_pid) {
    if (unlink("$data/press-changes")) {
      my $opened = call($session, "ide.open_changes", {});
      add("pressed", ($opened ? $opened->{kind} : "none") . "\\n");
    }
    if (open(my $in, "<", "$data/call")) {
      my $asked = JSON::PP->new->utf8->decode(join "", <$in>);
      close $in;
      unlink "$data/call";
      put("told.next", JSON::PP->new->canonical->ascii->encode(call($session, $asked->{name}, $asked->{args}) || {}));
      rename "$data/told.next", "$data/told";
    }
    my $reply = call($session, "ide.next", {});
    my $ask = $reply && $reply->{kind} eq "ok" ? $reply->{data} : undef;
    unless ($ask) { select(undef, undef, undef, 0.3); next }
    add("asked", JSON::PP->new->canonical->encode($ask) . "\\n");
    my $from = $ask->{kind} eq "terminal" ? printed($session, $ask->{terminal}, 0) : 0;
    call($session, "ide.answered", { ask => $ask->{ask}, done => JSON::PP::true });
    next unless $ask->{kind} eq "terminal";
    for (1 .. 4) { select(undef, undef, undef, 0.25); $from = printed($session, $ask->{terminal}, $from) }
  }
  exit 0;
}
`;

const SERVER = `use strict;
use IO::Socket::INET;
use IO::Socket::UNIX;
use JSON::PP ();
my %arg;
$arg{$ARGV[$_]} = $ARGV[$_ + 1] for 0 .. $#ARGV - 1;
my $data = $arg{"--server-data-dir"};
$SIG{PIPE} = "IGNORE";
sub put { open(my $out, ">", "$data/$_[0]") or die; print $out $_[1]; close $out }
BRIDGE_SIDE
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
 * Each start adds its mode to `starts` in the server's data folder. It also answers the host as
 * the editor's extension does, keeping what was asked in `asked` and what a terminal it was
 * shown printed in `ran`. A file `press-changes` in the server's data folder has it press the
 * button for the Changes page once, with the kind of the answer added to `pressed`. `probe` sets whether a page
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
  for (const [name, text] of FILES) writeFileSync(join(build, name), text.replace("BRIDGE_SIDE", () => BRIDGE));
  chmodSync(join(build, "bin/codium-server"), 0o755);
  const mode = (name) => writeFileSync(join(build, "mode"), `${name}\n`);
  mode("fast");
  const probe = (on) => (on ? writeFileSync(join(build, "probe"), "") : rmSync(join(build, "probe")));
  return { ide, build, mode, probe };
}

/** Waits until a view has loaded the stand-in's page. Until then the app keeps no view of the
 * editor, and the host ends an editor without one after a quarter of an hour. Inputs: the
 * server's data folder and the limit in ms. */
export const pageLoaded = (data, ms = 60_000) =>
  waitUntil("the stand-in editor's page in a view", () => existsSync(join(data, "loads")), Boolean, ms);

/** Whether a process of the stand-in, named by its file, has ended, and the words for it. */
function side(data, what, file) {
  const path = join(data, file);
  if (!existsSync(path)) return { ended: false, words: `its ${what} has not begun` };
  const pid = Number(readFileSync(path, "utf8"));
  let ended = false;
  try { process.kill(pid, 0); } catch (error) { ended = error.code === "ESRCH"; }
  return { ended, words: `its ${what} ${pid} ${ended ? "ended" : "runs"}` };
}

/** What makes calls through the stand-in's bridge, one at a time. Inputs: the server's data
 * folder and the limit of one call in ms. Output: a function of a call's name and arguments,
 * which gives the host's answer. It fails at once when the stand-in has ended, and a failure
 * says what of it still runs, whether the call was taken and what the server printed. */
export function caller(data, ms = 30_000) {
  const [asked, told, printed] = [join(data, "call"), join(data, "told"), join(data, "../server.log")];
  return async (name, args) => {
    writeFileSync(`${asked}.next`, JSON.stringify({ name, args }));
    renameSync(`${asked}.next`, asked);
    const seen = () => {
      const sides = [side(data, "page server", "pid"), side(data, "bridge", "bridge")];
      const taken = `the call was ${existsSync(asked) ? "not " : ""}taken`;
      const log = existsSync(printed) ? `\n${readFileSync(printed, "utf8").slice(-2000)}` : "";
      return { ended: sides.some((each) => each.ended), words: `${sides.map((each) => each.words).join(", ")}, ${taken}${log}` };
    };
    const answer = await waitUntil(`an answer to ${name}`, () => {
      const { ended } = seen();
      if (existsSync(told)) return readFileSync(told, "utf8");
      assert.ok(!ended, `no answer to ${name} can come`);
      return "";
    }, Boolean, ms).catch((error) => { throw new Error(`${error.message}\n${seen().words}`); });
    rmSync(told);
    const reply = JSON.parse(answer);
    assert.ok(reply.kind, `the host ended the connection with no answer to ${name}`);
    return reply;
  };
}
