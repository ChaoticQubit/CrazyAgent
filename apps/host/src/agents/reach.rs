use kernel_sandbox::model_proxy::{ModelHost, ModelProxy, Web};
use kernel_sandbox::net::{SandboxNetwork, SandboxRemote};
use kernel_sandbox::policy::AgentNetwork;

/// The refusal for a model endpoint that is neither on this computer nor an https host name,
/// which no tunnel can carry.
const ENDPOINT_REFUSED: &str = "agents_endpoint_refused";

/// The failure for a proxy that did not start.
const PROXY_UNAVAILABLE: &str = "agents_proxy_unavailable";

/// The network refusal on Windows, whose sandbox cannot reach a proxy on this computer.
const WINDOWS_UNHELD: &str = "agents_network_unavailable";

/// How one run reaches the network: what its sandbox may connect to, the proxy that carries
/// the rest, which lives as long as the run, and whether a model on this computer is
/// reached without it.
pub(crate) struct Reach {
    pub(crate) network: SandboxNetwork,
    pub(crate) proxy: Option<ModelProxy>,
    pub(crate) direct: bool,
}

/// What a Full access launch is given: no proxy, since no sandbox bounds its network and
/// the project's network choice does not apply.
pub(crate) fn unbounded() -> Reach {
    Reach {
        network: SandboxNetwork::Only(Vec::new()),
        proxy: None,
        direct: false,
    }
}

/// The network of one run under the project's choice. The sandbox reaches a model on this
/// computer at its port and everything else only through the proxy: the model's own hosts
/// under every choice, any public host at port 443 under Port 443 only and at any port
/// under Open. Inputs: the choice, the run's number and the model's endpoints, none for a
/// shell. Output: the reach, or the refusal.
pub(crate) fn reach(
    choice: AgentNetwork,
    run: i64,
    endpoints: &[&str],
) -> Result<Reach, &'static str> {
    let mut remotes = Vec::new();
    let mut hosts = Vec::new();
    let mut kept = Vec::new();
    for endpoint in endpoints {
        let remote = SandboxRemote::for_endpoint(endpoint).map_err(|_| ENDPOINT_REFUSED)?;
        if let SandboxRemote::Loopback(port) = remote {
            remotes.push(remote);
            kept.push(port);
            continue;
        }
        hosts.push(ModelHost::for_https(endpoint).ok_or(ENDPOINT_REFUSED)?);
    }
    let direct = !remotes.is_empty();
    let web = match choice {
        AgentNetwork::Open => Some(Web::Any),
        AgentNetwork::Https => Some(Web::Https),
        AgentNetwork::None => None,
    };
    if web.is_none() && hosts.is_empty() {
        return Ok(Reach {
            network: SandboxNetwork::Only(remotes),
            proxy: None,
            direct,
        });
    }
    if cfg!(windows) {
        return Err(WINDOWS_UNHELD);
    }
    let proxy = match web {
        Some(web) => ModelProxy::bind_web(run, hosts, web, &kept),
        None => ModelProxy::bind(run, hosts, None, &kept),
    }
    .map_err(|_| PROXY_UNAVAILABLE)?;
    remotes.push(SandboxRemote::Loopback(proxy.port()));
    Ok(Reach {
        network: SandboxNetwork::Only(remotes),
        proxy: Some(proxy),
        direct,
    })
}
