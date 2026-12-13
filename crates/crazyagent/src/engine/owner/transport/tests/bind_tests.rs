use super::*;

#[tokio::test]
async fn partial_bind_failure_removes_created_keys_and_stops_owner() {
    let root = tempfile::tempdir_in(std::fs::canonicalize("/tmp").unwrap()).unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let long = root.path().join("x".repeat(100));
    std::fs::create_dir(&long).unwrap();
    std::fs::set_permissions(&long, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = long.join(SOCKET);
    let address = kernel_processes::socket_address::address(&path).unwrap();
    let link = address.parent().unwrap();
    std::fs::remove_file(link).unwrap();
    std::fs::create_dir(link).unwrap();
    let expected = kernel_processes::spawn_gate::bind_unix(&path)
        .err()
        .unwrap()
        .to_string();
    assert_eq!(expected, "socket_alias_unsafe");
    let config =
        crate::config::resolve_config(&root.path().join("g"), &root.path().join("p")).unwrap();
    let engine = Arc::new(
        Engine::open(&root.path().join("engine.db"), config.clone())
            .await
            .unwrap(),
    );
    let error = OwnerServer::bind(&long, engine.clone(), &config)
        .await
        .err()
        .unwrap();
    assert_eq!(error.0, expected);
    assert_eq!(std::fs::read_dir(&long).unwrap().count(), 0);
    std::fs::remove_dir(link).unwrap();
    let (server, _) = OwnerServer::bind(root.path(), engine.clone(), &config)
        .await
        .unwrap();
    let (stop, stopped) = oneshot::channel();
    stop.send(()).unwrap();
    server.run(stopped).await.unwrap();
    engine.close().await.unwrap();
}
