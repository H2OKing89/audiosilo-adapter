//! A host for `details::display`: one library title and a session store.
use audible_application::{
    clock::{Clock, UnixTime},
    deadline::Deadline,
    library::details::{
        Fields, Issue, Key,
        display::{
            Display, DisplayPorts, Mode, Originals, Permission, Permissions, Preview, Query,
            Request, Snapshot,
            store::{Action, Address, Library, Store},
        },
        flow::Binding,
        policy::Grant,
        product,
    },
};
use audible_domain::{
    library::metadata::{
        comparison::{Coverage, Namespace, Reason},
        evidence::Target,
        fields::{Contributor, DurationValue, Language, Unit},
        identity::Identifier,
    },
    marketplace::{LOCALES, require},
};
use audible_memory::Assignments;
use audiosilo_adapter::SELECTION_ID;
use std::time::Duration;

/// The fields of a library title that `comparison` reads.
pub fn original(title: &str, language: &str, minutes: &str, narrators: &[&str]) -> Fields {
    Fields {
        title: Some(title.into()),
        abridged: Some(false),
        spoken: Some(vec![Language {
            original: language.into(),
            tag: None,
        }]),
        runtime: Some(DurationValue {
            original: minutes.into(),
            unit: Unit::Minutes,
            ..DurationValue::default()
        }),
        narrators: Some(
            narrators
                .iter()
                .map(|name| Contributor {
                    name: Some((*name).into()),
                    ..Contributor::default()
                })
                .collect(),
        ),
        ..Fields::default()
    }
}

pub struct Shelf {
    request: Request,
    fields: Fields,
    session: Assignments,
}

impl Shelf {
    pub fn new(market: &str, asin: &str, fields: Fields) -> Self {
        let product = product::id(require(market).unwrap(), &Key::Title(asin.into()));
        let library = Library {
            owner: "owner".into(),
            library: "books".into(),
            generation: "one".into(),
        };
        Self {
            request: Request {
                reader: "reader".into(),
                task: "display".into(),
                source: SELECTION_ID.into(),
                address: Address { library, product },
            },
            fields,
            session: Assignments::default(),
        }
    }

    fn key(&self) -> Identifier {
        Identifier::Assigned(self.request.address.product.clone())
    }

    fn target(&self) -> Target {
        Target {
            product: self.request.address.product.clone(),
            recordings: vec![],
            edition_numbers: vec![],
        }
    }

    fn ports(&self) -> DisplayPorts<'_> {
        DisplayPorts {
            permissions: self,
            originals: self,
            clock: self,
            cache: None,
            store: Store::Session(&self.session),
        }
    }

    pub async fn display(&self, source: &Binding<'_>, mode: Mode, deadline: Deadline) -> Display {
        self.ports()
            .display(
                source,
                &self.request,
                Query::Lookup(self.key()),
                mode,
                deadline,
            )
            .await
            .unwrap()
    }

    async fn preview(&self, source: &Binding<'_>, deadline: Deadline) -> Preview {
        self.ports()
            .preview(source, &self.request, Query::Lookup(self.key()), deadline)
            .await
            .unwrap()
    }

    /// Why the only choice is not displayed without a review.
    pub async fn reasons(&self, source: &Binding<'_>, deadline: Deadline) -> Vec<Reason> {
        let preview = self.preview(source, deadline).await;
        let [choice] = preview.choices() else {
            panic!("expected one choice")
        };
        choice.evidence.comparison.reasons.clone()
    }

    /// The user accepts the only choice.
    pub async fn accept(&self, source: &Binding<'_>, deadline: Deadline) {
        let preview = self.preview(source, deadline).await;
        assert_eq!(preview.choices().len(), 1);
        self.ports()
            .decide(source, &self.request, &preview, 0, Action::Accept, deadline)
            .await
            .unwrap();
    }
}

impl Clock for Shelf {
    fn now(&self) -> UnixTime {
        UnixTime::SinceEpoch(Duration::ZERO)
    }
}

#[async_trait::async_trait]
impl Permissions for Shelf {
    async fn permission(&self, request: &Request, _: Deadline) -> Result<Permission, Issue> {
        let mut grant = Grant::new(&request.reader, &request.task, &request.source);
        grant.target = Some(self.target());
        grant.keys.push(self.key());
        Ok(Permission {
            grant,
            address: self.request.address.clone(),
            edit: true,
            cache: None,
            comparable: Some(Namespace {
                issuer: "audible".into(),
                scheme: "asin".into(),
                markets: LOCALES.iter().map(|l| l.country_code.into()).collect(),
            }),
        })
    }
}

#[async_trait::async_trait]
impl Originals for Shelf {
    async fn original(&self, address: &Address, _: Deadline) -> Result<Snapshot, Issue> {
        Ok(Snapshot {
            address: address.clone(),
            target: self.target(),
            fields: self.fields.clone(),
            revision: vec![1],
            coverage: Coverage {
                observed_markets: true,
                complete_narrators: true,
                spoken_languages: true,
            },
        })
    }
}
