//! The proxy from the settings is given to the web library as environment variables at start.
//! This checks that a client made after that really goes through the proxy, and that an
//! address of the home network does not. It is alone in this file because the variables
//! hold for the whole process.

use std::io::Read;
use std::net::TcpListener;

#[tokio::test(flavor = "multi_thread")]
async fn a_client_goes_through_the_proxy_but_not_for_the_home_network() {
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    // SAFETY: the only test of this process, before any client is made.
    unsafe {
        std::env::set_var("HTTP_PROXY", &address);
        std::env::set_var("HTTPS_PROXY", &address);
        std::env::set_var("NO_PROXY", "localhost,127.0.0.1,192.168.0.0/16");
    }
    let seen = std::thread::spawn(move || {
        let (mut stream, _) = proxy.accept().unwrap();
        let mut start = [0u8; 64];
        let read = stream.read(&mut start).unwrap();
        String::from_utf8_lossy(&start[..read]).into_owned()
    });
    let client = ar_indexers::newznab::http_client();
    // The proxy only listens and never answers, so the request itself fails; it must arrive there.
    let _ =
        tokio::time::timeout(std::time::Duration::from_secs(3), client.get("http://indexer.example/api").send()).await;
    let request = seen.join().unwrap();
    assert!(request.starts_with("GET http://indexer.example/api"), "{request}");

    // An address of the home network is asked directly: nothing listens there, so it fails at once
    // and not by way of the proxy.
    let home = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = home.local_addr().unwrap().port();
    let direct = std::thread::spawn(move || home.accept().is_ok());
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        client.get(format!("http://127.0.0.1:{port}/x")).send(),
    )
    .await;
    assert!(direct.join().unwrap());
}
