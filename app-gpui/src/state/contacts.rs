//! The people the account knows by name: the address book and push names the
//! backend reports, for starting a chat with someone who has none yet.

use std::collections::HashMap;

use gpui::Context;
use zapfast::model::{Contact, phone_of};
use zapfast::util::search_key;

/// One person the new-chat list can show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    /// The chat id: the phone number's address.
    pub id: String,
    /// The name as written: the saved one, the push name, else `+number`.
    pub name: String,
    /// The number, digits only.
    pub phone: String,
}

#[derive(Debug, Default)]
pub struct Contacts {
    by_id: HashMap<String, Contact>,
}

impl Contacts {
    /// Contacts the backend reported; one already known is replaced.
    pub fn upsert(&mut self, contacts: Vec<Contact>, cx: &mut Context<Self>) {
        let mut changed = false;
        for contact in contacts {
            // Only people with a phone number can be started a chat with here.
            if phone_of(&contact.id).is_none() {
                continue;
            }
            if self.by_id.get(&contact.id) != Some(&contact) {
                self.by_id.insert(contact.id.clone(), contact);
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// The name shown for `id`, if the account knows one.
    pub fn name_of(&self, id: &str) -> Option<String> {
        self.by_id.get(id)?.display_name().map(str::to_owned)
    }

    /// The people that match `query` (a name, ignoring case and accents, or
    /// part of a number), by name. An empty query lists everyone. Only people
    /// with a name are listed: a number alone is a push name nobody saved.
    pub fn find(&self, query: &str) -> Vec<Person> {
        let needle = search_key(query.trim());
        let digits: String = query.chars().filter(char::is_ascii_digit).collect();
        let mut found: Vec<Person> = self
            .by_id
            .values()
            .filter_map(|contact| {
                let phone = phone_of(&contact.id)?;
                let name = contact.display_name()?;
                let by_name = needle.is_empty() || search_key(name).contains(&needle);
                let by_phone = digits.len() >= 3 && phone.contains(&digits);
                (by_name || by_phone).then(|| Person {
                    id: contact.id.clone(),
                    name: name.to_owned(),
                    phone: phone.to_owned(),
                })
            })
            .collect();
        found.sort_by_cached_key(|person| (search_key(&person.name), person.id.clone()));
        found
    }
}

/// The chat id for a phone number typed as people write it (`+55 11 91234-5678`),
/// or `None` when it does not look like one: 8 to 15 digits, ITU's range.
pub fn id_for_number(typed: &str) -> Option<String> {
    let mut digits = String::new();
    for c in typed.chars() {
        match c {
            '0'..='9' => digits.push(c),
            '+' | ' ' | '-' | '(' | ')' | '.' => {}
            _ => return None,
        }
    }
    (8..=15)
        .contains(&digits.len())
        .then(|| format!("{digits}@s.whatsapp.net"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};

    fn contact(phone: &str, name: Option<&str>, push: Option<&str>) -> Contact {
        Contact {
            id: format!("{phone}@s.whatsapp.net"),
            full_name: name.map(str::to_owned),
            first_name: None,
            push_name: push.map(str::to_owned),
        }
    }

    #[gpui::test]
    fn people_are_found_by_name_without_accents_or_by_number(cx: &mut TestAppContext) {
        let contacts = cx.new(|_| Contacts::default());
        contacts.update(cx, |contacts, cx| {
            contacts.upsert(
                vec![
                    contact("5511911110002", Some("Bruno Lima"), None),
                    contact("5511911110001", Some("Ana Souza"), None),
                    contact("5511911110005", None, Some("Érica")),
                    // No name at all, and a group: neither is listed.
                    contact("5511911110006", None, None),
                    Contact {
                        id: "120363000000000001@g.us".into(),
                        full_name: Some("Família".into()),
                        ..Contact::default()
                    },
                ],
                cx,
            )
        });
        let names = |query: &str, cx: &mut TestAppContext| -> Vec<String> {
            contacts.read_with(cx, |contacts, _| {
                contacts.find(query).into_iter().map(|p| p.name).collect()
            })
        };
        assert_eq!(names("", cx), ["Ana Souza", "Bruno Lima", "Érica"]);
        assert_eq!(names("erica", cx), ["Érica"]);
        assert_eq!(names("LIMA", cx), ["Bruno Lima"]);
        assert_eq!(names("11911110001", cx), ["Ana Souza"]);
        assert_eq!(names("zzz", cx), Vec::<String>::new());
        assert_eq!(contacts.read_with(cx, |c, _| c.len()), 4);
    }

    #[test]
    fn typed_numbers_become_chat_ids() {
        assert_eq!(
            id_for_number("+55 (11) 91234-5678").as_deref(),
            Some("5511912345678@s.whatsapp.net")
        );
        assert_eq!(id_for_number("1234567"), None, "too short");
        assert_eq!(id_for_number("1234567890123456"), None, "too long");
        assert_eq!(id_for_number("ana"), None);
        assert_eq!(id_for_number("12345678 x"), None);
    }
}
