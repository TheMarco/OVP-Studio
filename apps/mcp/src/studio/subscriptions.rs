//! Optional live resource for the desktop bridge. A notification carries only
//! the subscribed URI. A client always reads the latest authorized snapshot
//! and recovers missed edits from the journal via timeline_changes.
use super::*;
use std::sync::mpsc;

pub(super) const PREFIX: &str = "ovp://studio/timeline/";
fn parts(uri: &str) -> Option<(&str, &str)> {
    let (project, cut) = uri.strip_prefix(PREFIX)?.split_once('/')?;
    (ovp_format::is_valid_id(project) && ovp_format::is_valid_id(cut)).then_some((project, cut))
}

impl ProjectAccess {
    /// Background reads must not open a new connection prompt, switch cuts
    /// or follow the same project ID into a different editor instance.
    pub(super) fn watch(&self, client: &Client, req: &Value) -> Option<Value> {
        let host = self.host.upgrade()?;
        let (project, cut) = parts(req["params"]["uri"].as_str()?)?;
        if let Some(id) = req["params"]["instance"].as_str() {
            if self.instance != id {
                return None;
            }
        }
        let id = {
            let d = self.decisions.lock().unwrap();
            if d.closed || d.denied.contains_key(&client.denial_key) {
                return None;
            }
            d.approved.get(&client.binding)?.clone()
        };
        let grant = host
            .session
            .paired_client(&id, Some(&client.binding))
            .ok()?;
        if grant.project_id != project {
            return None;
        }
        if host.automatic_paused() {
            // A subscribed relay may retry this same editor, without receiving
            // timeline data or opening another approval prompt.
            return req["params"]["instance"]
                .is_string()
                .then(|| json!({"suspended":true}));
        }
        let mut status = host
            .session
            .collaboration_request(
                &grant,
                cut,
                &json!({"command":"status","projectId":project}),
            )
            .ok()?;
        // An expiring lease must not generate a stream of countdown updates.
        for entry in status["participants"].as_array_mut()? {
            entry.as_object_mut()?.remove("expiresInMs");
            entry.as_object_mut()?.remove("reservationExpiresInMs");
        }
        Some(json!({"instance":self.instance,"status":status}))
    }
}

#[derive(Clone)]
struct Watch {
    client: String,
    instance: String,
    last: Value,
    serial: uuid::Uuid,
}
#[derive(Default)]
pub(super) struct Subscriptions(Mutex<BTreeMap<String, Watch>>);

enum Probe {
    Ready(String, Value),
    Interrupted,
    Denied,
}

fn classify(reply: io::Result<Value>) -> Probe {
    match reply {
        Err(_) => Probe::Interrupted,
        Ok(v) if v["suspended"] == true => Probe::Interrupted,
        Ok(mut v) if v["instance"].is_string() && v["status"].is_object() => Probe::Ready(
            v["instance"].as_str().unwrap().to_owned(),
            v["status"].take(),
        ),
        _ => Probe::Denied,
    }
}
fn probe(client: &str, uri: &str, instance: Option<&str>) -> Probe {
    let req = json!({"method":"studio/watch","params":{"uri":uri,"instance":instance}});
    classify(socket::send(client, &req))
}

impl Subscriptions {
    pub(super) fn request(&self, client: Option<&str>, req: &Value) -> Value {
        let id = &req["id"];
        let result = |v: Value| json!({"jsonrpc":"2.0","id":id,"result":v});
        let error = |message: &str| json!({"jsonrpc":"2.0","id":id,"error":{"code":-32002,"message":message}});
        let Some(client) = client else {
            return error("Initialize the editor bridge first.");
        };
        let Some(uri) = req["params"]["uri"].as_str().filter(|s| parts(s).is_some()) else {
            return error("Unknown timeline URI.");
        };
        let method = &req["method"];
        if method == "resources/unsubscribe" {
            self.0.lock().unwrap().remove(uri);
            return result(json!({}));
        }
        let previous = self.0.lock().unwrap().get(uri).map(|w| w.instance.clone());
        let Probe::Ready(instance, last) = probe(client, uri, previous.as_deref()) else {
            return error("Timeline unavailable. Inspect the active project and check access.");
        };
        if method == "resources/read" {
            return result(
                json!({"contents":[{"uri":uri,"mimeType":"application/json","text":last.to_string()}]}),
            );
        }
        let mut watches = self.0.lock().unwrap();
        if watches.len() >= 8 && !watches.contains_key(uri) {
            return error("Unsubscribe from an idle cut first.");
        }
        watches.insert(
            uri.into(),
            Watch {
                client: client.into(),
                instance,
                last,
                serial: uuid::Uuid::new_v4(),
            },
        );
        result(json!({}))
    }

    fn update<W: Write>(
        &self,
        writer: &Mutex<W>,
        uri: &str,
        serial: uuid::Uuid,
        status: Probe,
    ) -> io::Result<()> {
        let mut watches = self.0.lock().unwrap();
        let Some(watch) = watches.get_mut(uri).filter(|w| w.serial == serial) else {
            return Ok(());
        };
        match status {
            Probe::Interrupted => {
                // Force a single refresh on recovery, even at the same revision.
                watch.last = Value::Null;
                return Ok(());
            }
            Probe::Ready(instance, value) if instance == watch.instance => {
                if watch.last == value {
                    return Ok(());
                }
                watch.last = value;
            }
            _ => {
                watches.remove(uri);
            }
        }
        // Serialize notifications with responses and unsubscriptions.
        let message = json!({"jsonrpc":"2.0","method":"notifications/resources/updated","params":{"uri":uri}});
        let mut writer = writer.lock().unwrap();
        writeln!(writer, "{message}")?;
        writer.flush()
    }

    pub(super) fn monitor<W: Write>(&self, writer: &Mutex<W>, stop: mpsc::Receiver<()>) {
        while let Err(mpsc::RecvTimeoutError::Timeout) =
            stop.recv_timeout(Duration::from_millis(450))
        {
            let checks: Vec<_> = self
                .0
                .lock()
                .unwrap()
                .iter()
                .map(|(key, w)| (key.clone(), w.client.clone(), w.instance.clone(), w.serial))
                .collect();
            for (uri, client, instance, serial) in checks {
                if !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    return;
                }
                let next = probe(&client, &uri, Some(&instance));
                if self.update(writer, &uri, serial, next).is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notifications_are_scoped_coalesced_and_stop_on_access_loss() {
        let watches = Subscriptions::default();
        let uri = "ovp://studio/timeline/film/main";
        let serial = uuid::Uuid::new_v4();
        let first = json!({"revision":1});
        watches.0.lock().unwrap().insert(
            uri.into(),
            Watch {
                client: "test".into(),
                instance: "test".into(),
                last: first.clone(),
                serial,
            },
        );
        let out = Mutex::new(Vec::new());
        let ready = |status| Probe::Ready("test".into(), status);
        watches
            .update(&out, uri, serial, ready(first.clone()))
            .unwrap();
        watches
            .update(&out, uri, uuid::Uuid::new_v4(), Probe::Denied)
            .unwrap();
        for failed in [
            classify(Ok(json!({"suspended":true}))),
            classify(Err(io::ErrorKind::TimedOut.into())),
        ] {
            watches.update(&out, uri, serial, failed).unwrap();
        }
        assert!(out.lock().unwrap().is_empty());
        watches.update(&out, uri, serial, ready(first)).unwrap();
        watches
            .update(&out, uri, serial, ready(json!({"revision":2})))
            .unwrap();
        watches
            .update(&out, uri, serial, classify(Ok(Value::Null)))
            .unwrap();
        watches
            .update(&out, uri, serial, ready(json!({"revision":3})))
            .unwrap();
        let raw = String::from_utf8(out.into_inner().unwrap()).unwrap();
        assert_eq!(raw.lines().count(), 3);
        for line in raw.lines() {
            let msg: Value = serde_json::from_str(line).unwrap();
            assert_eq!(msg["params"], json!({"uri":uri}));
        }
    }
}
