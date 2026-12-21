//! A disposable BookOrbit server in memory. Every invocation starts fresh.
#[path = "../fixture.rs"]
mod fixture;

use serde_json::{Value, json};
use sinopia_kosync::*;

struct Memory(Value);

impl Sender for Memory {
    fn send(&mut self, req: Request) -> Result<Response, TransportError> {
        println!("{} {}", req.method, req.url);
        let reply = match req.method {
            "GET" => self.0.clone(),
            "PUT" => {
                self.0 = serde_json::from_slice(&req.body).unwrap();
                json!({"document":self.0["document"], "timestamp":self.0["timestamp"]})
            }
            _ => panic!("unexpected method"),
        };
        Ok(Response {
            status: 200,
            headers: vec![],
            body: reply.to_string().into_bytes(),
        })
    }
}

fn main() -> Result<(), Error> {
    let decision = match std::env::args().nth(1).as_deref() {
        Some("push") => Decision::PushLocal,
        Some("use") => Decision::UseRemote,
        None | Some("keep") => Decision::KeepLocal,
        _ => panic!("choose keep, use or push"),
    };
    let (local, map) = fixture::sample();
    let remote = map
        .entries
        .iter()
        .find(|p| p.pointer == "/body/DocFragment[2]/body/p[1]/em/text().0")
        .expect("synthetic sea passage");
    let server = Memory(json!({
        "document":local.document.digest(),
        "progress":remote.pointer,
        "percentage":fixture::fraction(remote.position),
        "device":"test reader", "device_id":"other", "timestamp":100,
    }));
    let mut client = Client::loopback(
        server,
        8787,
        Service::BookOrbit,
        "fixture",
        "fixture-pass",
        "Sinopia",
        "local",
    )?;
    println!("Synthetic BookOrbit exchange in memory");
    let preview = client.pull(&local, &map)?;
    println!("{:?}", preview.relation());
    println!("Whole-book progress by normalized Unicode scalar count");
    println!(
        "Remote {:6.2}%   {}",
        preview.remote().unwrap().percentage * 100.0,
        preview.incoming().unwrap().text
    );
    println!(
        "Local  {:6.2}%   {}",
        local.whole_book_fraction * 100.0,
        preview.outgoing().unwrap().text
    );
    match preview.decide(&local, decision) {
        Ok(outcome) => println!("{outcome:?}"),
        Err(Error::ReviewOnly) => {
            println!("Review only. No verified client capture for this passage.")
        }
        Err(error) => return Err(error),
    }
    println!("After review   {:?}", client.pull(&local, &map)?.relation());
    Ok(())
}
