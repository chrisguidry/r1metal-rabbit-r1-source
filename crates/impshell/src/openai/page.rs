use crate::log;
use crate::net::{names, web};
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::http::Target;
use r1_funcore::domain::web::open::{Opening, to_unopened_line};
use r1_funcore::domain::web::page::{HEADERS, check_head};
use r1_funcore::net::fetch::Fetched;
use r1_funcore::net::public::{NOT_PUBLIC, are_public};
use r1_funcore::net::tls::Purpose;
use r1_funcore::openai::page::Opened;
use std::io;
use std::net::IpAddr;
use std::time::Instant;

/// Opens the page at `target` for a model in the stay `down`: fetched as the browser fetches one, but from public servers alone, wherever the asker is sent on to; none where it is not read, which the log tells.
pub fn open(target: Target, down: &NetworkDown) -> Option<Opened> {
    open_by(target, down, |host| names::resolve_all(&[host], down).swap_remove(0), are_public)
}

fn open_by(
    target: Target,
    down: &NetworkDown,
    resolve: impl Fn(&str) -> io::Result<Vec<IpAddr>>,
    is_allowed: impl Fn(&[IpAddr]) -> bool,
) -> Option<Opened> {
    let start = Instant::now();
    let mut opening = Opening::new(target);
    let opened = loop {
        let fetched = fetch(opening.target(), down, &resolve, &is_allowed);
        if let Some(opened) = opening.take(fetched.map_err(|e| e.to_string())) {
            break opened;
        }
    };
    opened
        .inspect(|page| log!("{}", page.to_log_line(start.elapsed().as_millis())))
        .inspect_err(|reason| log!("{}", to_unopened_line(reason)))
        .ok()
}

// The connection goes to the addresses that were checked, and no name is looked up again between.
fn fetch(
    target: &Target,
    down: &NetworkDown,
    resolve: impl Fn(&str) -> io::Result<Vec<IpAddr>>,
    is_allowed: impl Fn(&[IpAddr]) -> bool,
) -> io::Result<Fetched> {
    let start = Instant::now();
    let addresses = resolve(&target.host)?;
    if !is_allowed(&addresses) {
        return Err(io::Error::other(NOT_PUBLIC));
    }
    let stream = web::connect(target, &addresses, Purpose::Http, start, down)?;
    web::fetch(stream, target, &HEADERS, start, |head| check_head(head, target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::served::{listen, serve_answers};
    use crate::wifi::radio::tests::up;
    use r1_funcore::codec::http::Target;
    use std::cell::RefCell;

    const PAGE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<title>Tides</title><body><p>High at noon.</p>";

    fn sent_on(address: &str) -> Vec<u8> {
        format!("HTTP/1.1 302 Found\r\nLocation: {address}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .into_bytes()
    }

    fn literal(host: &str) -> io::Result<Vec<IpAddr>> {
        Ok(vec![host.parse().map_err(io::Error::other)?])
    }

    // The tests' own server stands in for a public one.
    fn is_served_or_public(addresses: &[IpAddr]) -> bool {
        addresses.iter().all(IpAddr::is_loopback) || are_public(addresses)
    }

    #[test]
    fn page_opened_where_it_is_sent_on_to() {
        let (last, _) = serve_answers("/new", vec![PAGE.to_vec()]);
        let (first, requests) =
            serve_answers("/old", vec![sent_on(&format!("https://{}:{}/new", last.host, last.port))]);
        let page = open_by(first, &up(), literal, is_served_or_public).expect("a page");
        assert!(format!("{page:?}").starts_with("Opened"));
        let request = requests.recv().unwrap().remove(0).1;
        assert!(request.starts_with("GET /old HTTP/1.1") && !request.contains("Authorization"), "{request}");
    }

    #[test]
    fn page_of_the_devices_own_network_refused() {
        for address in ["https://127.0.0.1/", "https://192.168.1.1/", "https://[::1]/", "https://[fd00::1]/"] {
            assert_eq!(open(Target::parse(address).unwrap(), &up()), None, "{address}");
        }
        let (target, listener) = listen("/secret");
        listener.set_nonblocking(true).unwrap();
        assert_eq!(open(target, &up()), None);
        assert!(listener.accept().is_err(), "nobody was connected to");
    }

    #[test]
    fn name_of_a_private_address_refused() {
        let (target, listener) = listen("/secret");
        listener.set_nonblocking(true).unwrap();
        let inside = Target { host: "inside.example".into(), ..target };
        let asked = RefCell::new(Vec::new());
        let resolve = |host: &str| {
            asked.borrow_mut().push(host.to_string());
            Ok(vec![IpAddr::from([1, 1, 1, 1]), IpAddr::from([127, 0, 0, 1])])
        };
        assert_eq!(open_by(inside, &up(), resolve, are_public), None);
        assert_eq!(asked.into_inner(), ["inside.example"]);
        assert!(listener.accept().is_err(), "neither of its addresses was connected to");
    }

    #[test]
    fn redirect_to_a_private_address_refused() {
        for inside in ["https://192.168.1.1/admin", "https://inside.example/admin", "https://[::ffff:10.0.0.1]/"] {
            let (target, requests) = serve_answers("/", vec![sent_on(inside)]);
            let asked = RefCell::new(Vec::new());
            let resolve = |host: &str| {
                asked.borrow_mut().push(host.to_string());
                if host == "inside.example" { Ok(vec![IpAddr::from([10, 0, 0, 1])]) } else { literal(host) }
            };
            assert_eq!(open_by(target, &up(), resolve, is_served_or_public), None, "{inside}");
            assert_eq!((requests.recv().unwrap().len(), asked.into_inner().len()), (1, 2), "both were looked at");
        }
    }
}
