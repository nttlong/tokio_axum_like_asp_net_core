use serde_json::json;
use unvs::web::dto;

#[dto]
#[serde(rename_all = "camelCase")]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[dto]
pub struct Address {
    pub city: String,
    pub lines: Vec<String>,
}

#[dto]
pub struct Customer {
    pub id: u64,
    pub address: Address,
    pub kind: CustomerKind,
}

#[dto]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CustomerKind {
    Person { birth_year: u16 },
    Company { vat: String },
}

#[dto(input)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub query: String,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[dto(output)]
pub struct Summary<'a> {
    pub name: &'a str,
}

#[test]
fn nested_generic_and_enum_dtos_round_trip() {
    let page = Page {
        items: vec![Customer {
            id: 9,
            address: Address {
                city: "Oslo".to_owned(),
                lines: vec!["Main 1".to_owned()],
            },
            kind: CustomerKind::Company {
                vat: "NO123".to_owned(),
            },
        }],
        total_count: 1,
        next_cursor: None,
    };
    let value = serde_json::to_value(&page).expect("serialize");
    assert_eq!(
        value,
        json!({
            "items": [{
                "id": 9,
                "address": {"city": "Oslo", "lines": ["Main 1"]},
                "kind": {"type": "company", "vat": "NO123"}
            }],
            "totalCount": 1
        })
    );
    let back: Page<Customer> = serde_json::from_value(value).expect("deserialize");
    assert_eq!(back.items[0].address.city, "Oslo");
    assert!(matches!(back.items[0].kind, CustomerKind::Company { .. }));
}

#[test]
fn input_and_output_dtos_are_one_directional() {
    let filter: Filter = serde_json::from_value(json!({"query": "x"})).expect("filter");
    assert_eq!(filter.query, "x");
    assert_eq!(filter.limit, None);
    assert!(serde_json::from_value::<Filter>(json!({"query": "x", "extra": 1})).is_err());
    let summary = Summary { name: "borrowed" };
    assert_eq!(
        serde_json::to_value(&summary).expect("summary"),
        json!({"name": "borrowed"})
    );
    let person: CustomerKind =
        serde_json::from_value(json!({"type": "person", "birth_year": 1990})).expect("kind");
    assert!(matches!(person, CustomerKind::Person { birth_year: 1990 }));
}
