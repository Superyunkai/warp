#![cfg(not(target_family = "wasm"))]

use std::net::TcpListener;

#[test]
fn desktop_rejects_http_before_connecting() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    warp_core::execution_mode::enable_offline_desktop();
    let client = http_client::Client::from_client_builder(
        reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(2)),
    )
    .unwrap();
    let request = client.get(url);
    assert!(futures::executor::block_on(request.send()).is_err());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
