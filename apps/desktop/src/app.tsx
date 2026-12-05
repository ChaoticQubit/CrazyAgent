import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { SessionContext, useLoad, useSession, type Loaded, type Session } from "./state";
import { engineVersions, plainError, unconfirmedLine, PROFILE_UNCONFIRMED_LINE, STUCK_SIGN_IN_LINE, type EngineVersions } from "./api";
import { ideFocus, type IdeFocus } from "./engine-client";
import { onChanged, startWatch } from "./engine-changes";
import { preloadLastIde } from "./api-ide";
import { loadTeamEvents, teamAttention } from "./api-projects";
import { loadQuestionCounts, pendingByProject, unseenQuestionAlerts, withPendingQuestions } from "./api-questions";
import { questionWatch } from "./notify";
import { displayText } from "./screens/conversation";
import { Home } from "./screens/dashboard";
import { DemoPage } from "./screens/demo/offer";
import { useLearningVisits } from "./screens/dashboard/learn";
import { Welcome } from "./screens/first-run";
import { AddFolder } from "./screens/intake/add-folder";
import { CloneFromGitHub } from "./screens/intake/clone";
import { sidebarFolders } from "./screens/intake/intake";
import { OnboardingReview } from "./screens/intake/onboarding";
import { AppMetrics } from "./screens/metrics";
import { useResetNotice } from "./screens/metrics/extras";
import { NewProjectFlow } from "./screens/new-project";
import { ProjectPage } from "./screens/project";
import { RestoreRecovery } from "./screens/restore-recovery";
import { Settings } from "./screens/settings";
import { UserDialogLayer, closeUserDialog, openUserDialog, useUserDialog } from "./screens/user-menu";
import { alertRoute, freshAlerts, unseenByProject, workingByProject } from "./screens/team/wake";
import { useKeptTerminalProjects } from "./screens/team/terminal-panel";
import { RestartEngine, UpdatesSettings, useEngineRestart, useUpdateWatch, type EngineRestart } from "./screens/settings/updates";
import { blocking, updateStore } from "./screens/settings/updates-state";
import { AppShell, Banner, BrandMark, Button, Icon, Sidebar, Skeleton, Toast, formatRoute, isUserMenuTab, navigate, parseRoute, shortcutKey, useRoute, type Route, type SidebarProject } from "./ui";
import { GoToLayer } from "./ui/go-to";
import { KeysHelpLayer } from "./plugins/keys-help";

/** Support details the engine-down screen copies, like the TUI's: what is wrong, the window
 * size and the time, never paths, accounts or secrets. Inputs: the window size and the time.
 * Output: plain text lines. */
export function supportDetails(width: number, height: number, now: Date): string {
  return `CrazyAgent desktop\nEngine: not running\nProblem: engine_unreachable\nWindow: ${Math.round(width)}x${Math.round(height)}\nTime: ${now.toISOString()}\n`;
}

const UPDATES_ROUTE: Route = { name: "settings", tab: "updates" };

/** The way to Updates from a full-window state that needs no engine, naming a release a
 * check already found. Output: the line and the Check for updates button. */
function UpdateLink() {
  const update = useSyncExternalStore(updateStore.subscribe, updateStore.get, updateStore.get);
  return <>
    {update.kind === "available" && <p>CrazyAgent {displayText(update.update.version)} is available.</p>}
    <span><Button variant="quiet" icon="refresh-cw" onClick={() => navigate(UPDATES_ROUTE)}>Check for updates</Button></span>
  </>;
}

/** The full-window state for an engine that isn't running: why the last start found none when
 * it says more, Try again, Restart engine, which reinstalls the login service for this app's
 * engine when it names a gone or temporary app path (RV-DS241-118), the support details and
 * Check for updates. Inputs: the retry handler and the start's problem. */
function EngineDown({ onRetry, problem }: { onRetry: () => void; problem: string | null }) {
  const [restart, restartNow] = useEngineRestart(onRetry);
  const update = useSyncExternalStore(updateStore.subscribe, updateStore.get, updateStore.get);
  const [copied, setCopied] = useState<"idle" | "copied" | { failed: string }>("idle");
  async function copy() {
    const details = supportDetails(window.innerWidth, window.innerHeight, new Date());
    try {
      await navigator.clipboard.writeText(details);
      setCopied("copied");
    } catch {
      setCopied({ failed: details });
    }
  }
  return <main id="main" className="full-state">
    <div className="box">
      <BrandMark />
      <Icon name="wifi-off" size={28} />
      <h1>CrazyAgent's engine isn't running</h1>
      <p className="secondary">Projects, accounts and agents live in the engine. Start it, then try again.</p>
      {problem && <p role="alert">{displayText(problem)}</p>}
      <span className="row"><Button variant="primary" icon="refresh-cw" onClick={onRetry}>Try again</Button>
        <Button icon="copy" onClick={() => void copy()}>Copy details for support</Button></span>
      <RestartEngine restart={restart} onRestart={restartNow} disabled={blocking(update)} />
      <UpdateLink />
      {copied === "copied" && <p className="secondary" role="status">Copied. Paste it into your message to support.</p>}
      {typeof copied === "object" && <><p className="secondary" role="alert">Couldn't copy. Select the details below and copy them.</p>
        <pre className="support-details">{copied.failed}</pre></>}
    </div>
  </main>;
}

/** Updates on its own, for when the engine is down, still starting, or first-run
 * setup is unfinished, so the owner can always check for and install an update. Back closes
 * the Updates dialog it stands in for. Input: the session. Output: the full-window page. */
function UpdatesAlone({ session }: { session: Session }) {
  return <SessionContext.Provider value={session}>
    <main id="main" className="full-state">
      <div className="box wide">
        <BrandMark />
        <h1>Updates</h1>
        <UpdatesSettings />
        <span><Button icon="arrow-left" onClick={() => { closeUserDialog(); navigate({ name: "home" }); }}>Back</Button></span>
      </div>
    </main>
    <Toast message={session.toast} />
  </SessionContext.Provider>;
}

/** The full-window state for an engine of another version than this app: the engine's own
 * message naming both versions, Restart engine on this app's version, Try again, and Check
 * for updates, since a newer app can also end the mismatch. Inputs: the version read, the
 * restart state, the handlers and whether an update install holds Restart engine off. */
export function EngineOutdatedView({ versions, restart, onRestart, onRetry, installing = false }: {
  versions: Loaded<EngineVersions>;
  restart: EngineRestart;
  onRestart: () => void;
  onRetry: () => void;
  installing?: boolean;
}) {
  const message = versions.kind === "ok" && versions.value.message ? displayText(versions.value.message) : plainError("engine_version_mismatch");
  return <main id="main" className="full-state">
    <div className="box">
      <BrandMark />
      <Icon name="refresh-cw" size={28} />
      <h1>CrazyAgent's engine needs a restart</h1>
      <p className="secondary">{message}</p>
      <RestartEngine restart={restart} onRestart={onRestart} primary disabled={installing} />
      <span><Button icon="refresh-cw" onClick={onRetry}>Try again</Button></span>
      <UpdateLink />
    </div>
  </main>;
}

function EngineOutdated({ onRetry }: { onRetry: () => void }) {
  const [versions] = useLoad(engineVersions);
  const [restart, restartNow] = useEngineRestart(onRetry);
  const update = useSyncExternalStore(updateStore.subscribe, updateStore.get, updateStore.get);
  return <EngineOutdatedView versions={versions} restart={restart} onRestart={restartNow} onRetry={onRetry} installing={blocking(update)} />;
}

function Launching() {
  return <div className="shell" aria-busy="true">
    <aside className="sidebar"><BrandMark /><Skeleton shape="line" count={6} /></aside>
    <main id="main" className="main"><div className="page"><div className="page-header"><Skeleton shape="line" /></div><Skeleton shape="card" count={6} /></div></main>
  </div>;
}

/** The routed screen inside the shell. Each project page and onboarding review is keyed by its
 * project id, so a switch to another project starts a fresh page and never keeps the last
 * project's master ticket, name, settings or late reads. Inputs: the route, the session and
 * each project's unseen team notification count for Home. Output: the screen element. */
export function Screen({ route, session, alerts }: { route: Route; session: Session; alerts?: Map<string, number> }) {
  const projects = session.projects.kind === "ok" ? session.projects.value : undefined;
  switch (route.name) {
    case "settings": return isUserMenuTab(route.tab) ? <Home alerts={alerts} />
      : <Settings tab={route.tab} action={route.action} account={route.account} skill={route.skill} />;
    case "new-project": return <NewProjectFlow step={route.step} />;
    case "add-project": return route.way === "clone" ? <CloneFromGitHub /> : <AddFolder />;
    case "demo": return <DemoPage />;
    case "onboarding": return <OnboardingReview key={route.id} id={route.id} />;
    case "metrics": return <AppMetrics projects={projects ?? []} />;
    case "project": return <ProjectPage key={route.id} id={route.id} tab={route.tab} name={projects?.find((project) => project.id === route.id)?.name} />;
    default: return <Home alerts={alerts} />;
  }
}

/** The shell's sidebar with its footer's user menu: the four dialogs it opens and the engine
 * restart, the same restart Updates uses, held off while an update install runs, and the
 * session reconnects once the engine is back. Inputs: the route, the projects, the profile
 * name and the session. */
function ShellSidebar({ route, projects, profileName, session }: { route: Route; projects: SidebarProject[] | undefined; profileName: string | undefined; session: Session }) {
  const [restart, restartNow] = useEngineRestart(session.retry);
  const update = useSyncExternalStore(updateStore.subscribe, updateStore.get, updateStore.get);
  const control = { held: blocking(update), busy: restart.kind === "busy", failure: restart.kind === "failed" ? restart.message : "", onRestart: restartNow };
  const menu = { open: useUserDialog(), onOpen: openUserDialog };
  return <Sidebar route={route} projects={projects} profileName={profileName} engine={session.engine} onRetry={session.retry} restart={control} menu={menu} />;
}

/** The whole app for one session and route: the engine-down or engine-outdated state, the
 * recovery screen for a restore that did not finish, the launch skeleton, the first-run
 * Welcome page while the profile is empty, or the shell with the
 * routed screen. Updates, by route or as the open dialog, opens on its own in place of all but
 * the shell, so an install that restarts the engine keeps it in view. In the shell a route to
 * Profile, Updates, GitHub or Projects folder opens that dialog over the page under it.
 * Inputs: the session, the current route, and the last shell page that was none of those four
 * with its address. */
export function AppView({ session, route, alerts, working, under, back }: { session: Session; route: Route; alerts?: Map<string, number>; working?: ReadonlyMap<string, number>; under?: Route; back?: string }) {
  const open = useUserDialog();
  const updates = route.name === "settings" && route.tab === "updates" || open === "updates";
  if (session.engine === "down" && !updates && session.engineProblem === plainError("engine_restore_broken")) {
    return <><RestoreRecovery onDone={session.retry} /><KeysHelpLayer /></>;
  }
  if (session.engine === "down") {
    if (updates) return <UpdatesAlone session={session} />;
    return <><EngineDown onRetry={session.retry} problem={session.engineProblem ?? null} /><KeysHelpLayer /></>;
  }
  if (session.engine === "outdated") return updates ? <UpdatesAlone session={session} /> : <EngineOutdated onRetry={session.retry} />;
  if (session.engine === "connecting" || session.profile.kind === "loading") return updates ? <UpdatesAlone session={session} /> : <Launching />;
  const profile = session.profile.kind === "ok" ? session.profile.value : undefined;
  const firstRun = session.profile.kind === "ok" && (session.profile.value === null || !session.profile.value.name.trim());
  if (firstRun && updates) return <UpdatesAlone session={session} />;
  if (firstRun || route.name === "welcome") {
    return <SessionContext.Provider value={session}>
      <Welcome profile={profile} onSaved={(_, next, note) => { if (note) session.showToast(note); void session.refreshProfile().then(() => navigate(next ?? { name: "home" }, true)); }}
        onSkip={(next, note) => { if (note) session.showToast(note); navigate(next ?? { name: "home" }, true); }} />
      <Toast message={session.toast} />
    </SessionContext.Provider>;
  }
  const asked = route.name === "settings" && isUserMenuTab(route.tab) ? route.tab : null;
  const page = asked === null ? route : under ?? { name: "home" };
  const toastOpen = session.toastOpen;
  const projects = session.projects.kind === "ok" ? [...session.projects.value.map((project) => {
    const unseen = alerts?.get(project.id) ?? 0;
    return { id: project.id, name: displayText(project.name), flag: unseen > 0 ? String(unseen) : undefined, working: working?.get(project.id) };
  }), ...sidebarFolders(session.found, session.intake, new Set(session.projects.value.map((project) => project.id)))
    .map((folder) => ({ ...folder, name: displayText(folder.name) }))] : undefined;
  return <SessionContext.Provider value={session}>
    <AppShell toast={<Toast message={session.toast} onOpen={toastOpen ? () => navigate(toastOpen) : undefined} />}
      sidebar={<ShellSidebar route={page} projects={projects} profileName={profile?.name} session={session} />}>
      {session.unconfirmed && <Banner action={<span className="row">
        <Button size="small" pending={session.unconfirmed.busy} pendingLabel="Checking..." onClick={() => void session.checkUnconfirmed()}>Check again</Button>
        {session.unconfirmed.outcome !== "in_progress" &&
          <Button size="small" disabled={session.unconfirmed.busy} onClick={() => void session.retryUnconfirmed()}>Retry</Button>}
        {session.unconfirmed.outcome === "not_recorded_at_barrier" &&
          <Button size="small" disabled={session.unconfirmed.busy} onClick={() => void session.dropUnconfirmed()}>Dismiss</Button>}
      </span>}>
        {unconfirmedLine(session.unconfirmed.intent, session.unconfirmed.outcome)}
      </Banner>}
      {session.profileCheck && <Banner action={<Button size="small" pending={session.profileCheck.busy} pendingLabel="Checking..."
        onClick={() => void session.checkProfile()}>Check again</Button>}>
        {PROFILE_UNCONFIRMED_LINE}
      </Banner>}
      {session.stuckSignIn && <Banner action={<Button size="small" pending={session.stuckSignIn.busy} pendingLabel="Clearing..."
        onClick={() => void session.clearStuckSignIn()}>Clear stuck sign-in</Button>}>
        {STUCK_SIGN_IN_LINE}
      </Banner>}
      <Screen route={page} session={session} alerts={alerts} />
      <UserDialogLayer asked={asked} under={page} back={back} />
      <GoToLayer projects={projects ?? []} project={page.name === "project" ? page.id : null} />
    </AppShell>
  </SessionContext.Provider>;
}

function useShortcuts() {
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!shortcutKey(event)) return;
      if (event.key === "n") { event.preventDefault(); navigate({ name: "new-project", step: "basics" }); }
      else if (event.key === ",") { event.preventDefault(); navigate({ name: "settings", tab: "accounts" }); }
      else if (event.key === "[") { event.preventDefault(); window.history.back(); }
      else if (event.key === "]") { event.preventDefault(); window.history.forward(); }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
}

const NONE_WORKING: ReadonlyMap<string, number> = new Map();

/** Keeps the map shown when a look reads the same counts, so a look that changed nothing never
 * renders the app's tree again (React skips a state set to the same object). Inputs: the map
 * shown and the one read now. Output: the map to keep. */
export function sameOrNext<M extends ReadonlyMap<string, number>>(shown: M, next: M): M {
  if (shown.size !== next.size) return next;
  for (const [key, value] of next) {
    if (shown.get(key) !== value) return next;
  }
  return shown;
}

/** What the sidebar shows from the team alert read: each project's flag count and its agents
 * at work. */
export interface TeamAlerts {
  alerts: Map<string, number>;
  working: ReadonlyMap<string, number>;
}

/** Watches the owner's team notifications and pending questions while the engine runs: it reads
 * them once, then after each engine change to the team or of unknown subject (v2.5 S3c, one
 * read at a time), shows a new notification as a toast, with Open to the Agents tab's
 * Questions for you drawer on an urgent question or an agent waiting in its terminal, keeps
 * the app icon badge at the unseen notifications plus the pending questions, and asks for
 * attention when a notification is new; a Normal question only counts toward the badge. The
 * same counts read drives the question notification watch, so the counts are read once per
 * look. Inputs: whether the engine runs and the toast action. Output: what each project's
 * sidebar flag counts and how many agents each has at work, none when a read fails or the
 * engine stops. */
export function useTeamAlerts(running: boolean, showToast: (message: string, open?: Route) => void): TeamAlerts {
  const [counts, setCounts] = useState<Map<string, number>>(() => new Map());
  const [working, setWorking] = useState<ReadonlyMap<string, number>>(NONE_WORKING);
  const toast = useRef(showToast);
  toast.current = showToast;
  useEffect(() => {
    if (!running) {
      setWorking(NONE_WORKING);
      return;
    }
    let live = true;
    let last: number | null = null;
    let shown = 0;
    let reading = false;
    let again = false;
    const watch = questionWatch((line) => toast.current(line));
    const look = async () => {
      const [result, questions] = await Promise.all([loadTeamEvents(), loadQuestionCounts()]);
      if (!live) return;
      const pending = questions.kind === "ok" ? pendingByProject(questions.value) : new Map<string, number>();
      if (result.kind === "ok") {
        const next = freshAlerts(last, result.value);
        last = next.last;
        const flags = withPendingQuestions(unseenByProject(result.value), unseenQuestionAlerts(result.value.projects), pending);
        const total = [...flags.values()].reduce((sum, count) => sum + count, 0);
        const busy = workingByProject(result.value);
        setCounts((shown) => sameOrNext(shown, flags));
        setWorking((shown) => sameOrNext(shown, busy));
        if (next.fresh[0]) toast.current(displayText(next.fresh[0].text), alertRoute(next.fresh[0]));
        if (next.fresh.length > 0 || total !== shown) void teamAttention(total, next.fresh.length > 0);
        shown = total;
      } else {
        setWorking(NONE_WORKING);
      }
      if (questions.kind === "ok") await watch.look(questions.value);
      if (result.kind === "not_ready" && questions.kind === "not_ready") stopHearing();
    };
    const read = async () => {
      if (reading) {
        again = true;
        return;
      }
      reading = true;
      try {
        do {
          again = false;
          await look();
        } while (again && live);
      } finally {
        reading = false;
      }
    };
    const stopHearing = onChanged(["team"], () => void read());
    void startWatch().then(() => {
      if (live) void read();
    });
    return () => {
      live = false;
      stopHearing();
      watch.stop();
    };
  }, [running]);
  return { alerts: counts, working };
}

/** The route a TUI "open in IDE" brings forward: the project's IDE tab.
 * Input: the focus the engine handed over. Output: the route. */
export function ideFocusRoute(focus: IdeFocus): Route {
  return { name: "project", id: focus.project, tab: "ide" };
}

/** Whether a focus the engine handed over still has to move the page: not while that
 * project's IDE tab already shows, whatever its section, so a reveal the desktop asked for
 * keeps its route and its answer. Inputs: the route shown and the focus. Output: true to move. */
export function ideFocusMoves(route: Route, focus: IdeFocus): boolean {
  return !(route.name === "project" && route.id === focus.project && route.tab === "ide");
}

/** Brings forward the IDE tab a TUI "open in IDE" asked for: while the engine runs, it takes
 * the waiting focus once, then after each engine change to the IDE or of unknown subject
 * (v2.5 S3c; a reveal wakes the watch with "ide"), and opens that project's IDE tab; the
 * desktop raises its window. Only a loaded IDE webview can take a reveal, so the desktop
 * asks the engine only while one is loaded. Input: whether the engine runs. */
function useIdeFocus(running: boolean) {
  useEffect(() => {
    if (!running) return;
    let live = true;
    const read = async () => {
      const focus = await ideFocus().catch(() => null);
      if (!live) return;
      if (focus && ideFocusMoves(parseRoute(window.location.hash), focus)) navigate(ideFocusRoute(focus));
    };
    const stopHearing = onChanged(["ide"], () => void read());
    void startWatch().then(() => {
      if (live) void read();
    });
    return () => {
      live = false;
      stopHearing();
    };
  }, [running]);
}

/** The page a user-menu dialog opens over and the address it came from. */
export interface PageUnder { route: Route; hash?: string }

/** The page a user-menu dialog opens over: the shown route with its live address, or the
 * page kept before for Welcome, a user-menu route, or a live address that names another page
 * because a navigation's hashchange has not landed yet. Inputs: the shown route, the live
 * hash and the page kept. Output: the page to keep. */
export function pageUnder(route: Route, hash: string, kept: PageUnder): PageUnder {
  if (route.name === "welcome" || (route.name === "settings" && isUserMenuTab(route.tab))) return kept;
  if (formatRoute(parseRoute(hash)) !== formatRoute(route)) return kept;
  return { route, hash: hash || undefined };
}

/** Preloads the last used project's IDE once per launch, after the window's first paint and once
 * the engine runs, so the app shows first and the IDE loads behind it (DEC-187). Input: whether
 * the engine runs. */
function useIdePreload(running: boolean) {
  const done = useRef(false);
  useEffect(() => {
    if (!running || done.current) return;
    done.current = true;
    window.requestAnimationFrame(() => window.requestAnimationFrame(() => void preloadLastIde()));
  }, [running]);
}

/** The desktop app: one engine session, the hash route, the app-wide shortcuts, the team
 * notification and question watch, the new free reset notice, the TUI's "open in IDE" focus
 * and the last used IDE's preload. */
export function App() {
  const route = useRoute();
  const session = useSession(route.name === "home");
  const under = useRef<PageUnder>({ route: { name: "home" } });
  under.current = pageUnder(route, typeof window === "undefined" ? "" : window.location.hash, under.current);
  useShortcuts();
  useUpdateWatch(session.showToast);
  const { alerts, working } = useTeamAlerts(session.engine === "running", session.showToast);
  useResetNotice(session.engine === "running", session.showToast);
  useIdeFocus(session.engine === "running");
  useIdePreload(session.engine === "running");
  useLearningVisits(route, session.engine === "running");
  useKeptTerminalProjects(session.projects, session.projectsMore);
  return <AppView session={session} route={route} alerts={alerts} working={working} under={under.current.route} back={under.current.hash} />;
}
