use source_formats::file_publication::{BoundDestination, Policy};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Source,
    Companion,
    Bsp,
    PublishedBsp,
    Pointfile,
    PlayMap,
}

struct Record {
    id: u64,
    owner: u64,
    kind: Kind,
    destination: BoundDestination,
}

#[derive(Default)]
struct State {
    serial: u64,
    records: Vec<Record>,
}

#[derive(Clone, Default)]
pub(crate) struct Authority(Arc<Mutex<State>>);

pub(crate) struct Binding {
    authority: Authority,
    owner: u64,
    pub source: Option<Claim>,
}

impl Default for Binding {
    fn default() -> Self {
        Self {
            authority: Authority::default(),
            owner: NEXT_OWNER.fetch_add(1, Ordering::Relaxed),
            source: None,
        }
    }
}

impl Binding {
    pub fn authority(&self) -> Authority {
        self.authority.clone()
    }

    pub fn attach(&mut self, authority: Authority) {
        assert!(self.source.is_none());
        self.authority = authority;
    }

    pub fn source(&self, destination: BoundDestination) -> Result<Claim, String> {
        let mut claims = self
            .authority
            .reserve(self.owner, vec![(Kind::Source, destination)])?;
        Ok(claims.remove(0))
    }

    pub fn companion(&self, path: &std::path::Path) -> Result<Claim, String> {
        let destination = BoundDestination::capture(path, Policy::FollowSource)
            .map_err(|error| format!("Companion BSP {}: {error}", path.display()))?;
        let mut claims = self
            .authority
            .reserve(self.owner, vec![(Kind::Companion, destination)])?;
        Ok(claims.remove(0))
    }

    pub fn outputs(
        &self,
        bsp: BoundDestination,
        pointfile: BoundDestination,
    ) -> Result<OutputClaims, String> {
        let mut claims = self.authority.reserve(
            self.owner,
            vec![(Kind::Bsp, bsp), (Kind::Pointfile, pointfile)],
        )?;
        let pointfile = claims.pop().expect("pointfile reservation exists");
        let bsp = claims.pop().expect("BSP reservation exists");
        Ok(OutputClaims { bsp, pointfile })
    }
}

impl Authority {
    pub fn play_map(&self, destination: BoundDestination) -> Result<Claim, String> {
        let owner = NEXT_OWNER.fetch_add(1, Ordering::Relaxed);
        let mut claims = self.reserve(owner, vec![(Kind::PlayMap, destination)])?;
        Ok(claims.remove(0))
    }

    fn reserve(
        &self,
        owner: u64,
        destinations: Vec<(Kind, BoundDestination)>,
    ) -> Result<Vec<Claim>, String> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for (index, (kind, destination)) in destinations.iter().enumerate() {
            if destinations[..index]
                .iter()
                .any(|(_, other)| overlaps(destination, other))
            {
                return Err(format!(
                    "Output destinations alias each other: {}",
                    destination.authored_path().display()
                ));
            }
            for record in &state.records {
                let same_output = record.owner == owner
                    && (record.kind == *kind
                        || (*kind == Kind::Bsp && record.kind == Kind::PublishedBsp));
                let shared_input = *kind == Kind::Companion
                    && matches!(record.kind, Kind::Companion | Kind::PublishedBsp);
                if same_output || shared_input {
                    continue;
                }
                if overlaps(destination, &record.destination) {
                    return Err(format!(
                        "{} conflicts with an owned {}: {}",
                        destination.authored_path().display(),
                        match record.kind {
                            Kind::Source => "source map",
                            Kind::Companion => "companion BSP",
                            Kind::Bsp | Kind::PublishedBsp | Kind::Pointfile => "build output",
                            Kind::PlayMap => "staged Play map",
                        },
                        record.destination.authored_path().display(),
                    ));
                }
            }
        }
        let mut claims = Vec::with_capacity(destinations.len());
        for (kind, destination) in destinations {
            state.serial += 1;
            let id = state.serial;
            state.records.push(Record {
                id,
                owner,
                kind,
                destination,
            });
            claims.push(Claim(Arc::new(Lease {
                authority: self.clone(),
                id,
            })));
        }
        Ok(claims)
    }
}

pub(crate) fn overlaps(a: &BoundDestination, b: &BoundDestination) -> bool {
    a.authored_path() == b.authored_path()
        || a.physical_path() == b.physical_path()
        || a.claim_slots()
            .iter()
            .any(|slot| b.claim_slots().contains(slot))
        || a.file_identities()
            .iter()
            .any(|identity| b.file_identities().contains(identity))
}

struct Lease {
    authority: Authority,
    id: u64,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self
            .authority
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.records.retain(|record| record.id != self.id);
    }
}

#[derive(Clone)]
pub(crate) struct Claim(Arc<Lease>);

impl Claim {
    pub fn destination(&self) -> BoundDestination {
        let state = self
            .0
            .authority
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state
            .records
            .iter()
            .find(|record| record.id == self.0.id)
            .expect("live claim has a retained destination")
            .destination
            .clone()
    }

    pub fn check_export(&self) -> Result<(), String> {
        let output = self.destination();
        let replacing = !output.file_identities().is_empty();
        let inputs = self
            .0
            .authority
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .records
            .iter()
            .filter(|record| {
                record.id != self.0.id && matches!(record.kind, Kind::Source | Kind::Companion)
            })
            .map(|record| record.destination.clone())
            .collect::<Vec<_>>();
        for input in inputs {
            let path = input.authored_path();
            let conflict = || {
                format!(
                    "Choose a different export file to preserve {}",
                    path.display()
                )
            };
            if overlaps(&input, &output) {
                return Err(conflict());
            }
            if !replacing {
                continue;
            }
            let current = match path.canonicalize() {
                Ok(current) => current,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("{}: {error}", path.display())),
            };
            let live = BoundDestination::capture(&current, Policy::DirectSource)
                .map_err(|error| format!("{}: {error}", current.display()))?;
            if overlaps(&live, &output) {
                return Err(conflict());
            }
        }
        Ok(())
    }

    pub fn published(&self, destination: BoundDestination) {
        let mut state = self
            .0
            .authority
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let record = state
            .records
            .iter_mut()
            .find(|record| record.id == self.0.id)
            .expect("live claim has a retained destination");
        if record.kind == Kind::Bsp {
            record.kind = Kind::PublishedBsp;
        }
        record.destination = destination;
    }
}

pub(crate) struct OutputClaims {
    pub bsp: Claim,
    pub pointfile: Claim,
}
