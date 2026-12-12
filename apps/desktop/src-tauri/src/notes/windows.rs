//! Toasts with the app's logo and a field to answer in.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

use mdesk_core::Notice;
use tauri::Manager;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::{IPropertyValue, TypedEventHandler},
    UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager},
    core::{HSTRING, IInspectable, Interface, Result},
};

/// A toast that is let go of is never heard of again.
static SHOWN: Mutex<Option<HashMap<String, ToastNotification>>> = Mutex::new(None);

pub fn start() {}

pub fn show(id: &str, n: &Notice) {
    if let Err(e) = toast(id, n) {
        eprintln!("a notification was not shown: {e}");
    }
}

pub fn gone(id: &str) {
    if let Some(shown) = &mut *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) {
        shown.remove(id);
    }
    let (tag, group) = names(id);
    let _ = ToastNotificationManager::History().and_then(|h| h.RemoveGroupedTagWithId(&tag, &group, &app_id()));
}

/// The installer registers mDesk under this name. Without that, Windows shows nothing.
fn app_id() -> HSTRING {
    super::APP.get().map(|app| HSTRING::from(&app.config().identifier)).unwrap_or_default()
}

fn names(id: &str) -> (HSTRING, HSTRING) {
    (HSTRING::from(super::short(id.as_bytes())), HSTRING::from("phone"))
}

fn toast(id: &str, n: &Notice) -> Result<()> {
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(layout(n, super::logo(n).map(|l| l.display().to_string()))))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    let (tag, group) = names(id);
    toast.SetTag(&tag)?;
    toast.SetGroup(&group)?;
    let to = id.to_owned();
    toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, args| {
        super::answered(&to, args.as_ref().and_then(|a| typed(a).ok()));
        Ok(())
    }))?;
    ToastNotificationManager::CreateToastNotifierWithId(&app_id())?.Show(&toast)?;
    SHOWN.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default().insert(id.to_owned(), toast);
    Ok(())
}

/// What is in the field. Fails for a click next to it.
fn typed(args: &IInspectable) -> Result<String> {
    let args = args.cast::<ToastActivatedEventArgs>()?;
    if args.Arguments()? != "reply" {
        return Err(windows::core::Error::empty());
    }
    Ok(args.UserInput()?.Lookup(&HSTRING::from("text"))?.cast::<IPropertyValue>()?.GetString()?.to_string())
}

fn layout(n: &Notice, logo: Option<String>) -> String {
    let logo = logo.map(|l| format!(r#"<image placement="appLogoOverride" src="{}"/>"#, escape(&l))).unwrap_or_default();
    let field = r#"<actions><input id="text" type="text" placeHolderContent="Reply"/><action content="Send" arguments="reply" hint-inputId="text"/></actions>"#;
    format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text><text placement="attribution">{}</text>{logo}</binding></visual>{}</toast>"#,
        escape(super::title(n)),
        escape(&n.text),
        escape(&n.app),
        if n.reply { field } else { "" },
    )
}

fn escape(text: &str) -> String {
    let allowed = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    text.chars().filter(allowed).fold(String::new(), |mut all, c| {
        match c {
            '&' => all.push_str("&amp;"),
            '<' => all.push_str("&lt;"),
            '>' => all.push_str("&gt;"),
            '"' => all.push_str("&quot;"),
            c => all.push(c),
        }
        all
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_reads_any_text() {
        let notice = Notice {
            key: "k".into(), app: "R&D <chat>".into(), title: "\"Ana\" <3 \u{1}".into(), text: "a\nb ]]> 🥳".into(),
            time: 1, reply: true, fresh: true, icon: Vec::new(),
        };
        let xml = XmlDocument::new().unwrap();
        xml.LoadXml(&HSTRING::from(layout(&notice, Some(r"C:\Temp & more\x.png".into())))).unwrap();
        let texts = xml.GetElementsByTagName(&HSTRING::from("text")).unwrap();
        assert_eq!(texts.Item(0).unwrap().InnerText().unwrap(), "\"Ana\" <3 ");
        assert_eq!(texts.Item(1).unwrap().InnerText().unwrap(), "a\nb ]]> 🥳");
        assert_eq!(texts.Item(2).unwrap().InnerText().unwrap(), "R&D <chat>");
    }
}
