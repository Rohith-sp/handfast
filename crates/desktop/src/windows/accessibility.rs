//! Reads the controls of apps and invokes their actions over UI Automation, the
//! Windows accessibility interface.

use super::system;
use crate::{Control, Controls, Error, Result};
use std::{
    collections::HashMap,
    sync::mpsc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HWND,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, SAFEARRAY,
            },
            Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound},
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation8, ExpandCollapseState_Collapsed, ExpandCollapseState_LeafNode,
                IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationCondition,
                IUIAutomationElement, IUIAutomationExpandCollapsePattern,
                IUIAutomationInvokePattern, IUIAutomationRangeValuePattern,
                IUIAutomationSelectionItemPattern, IUIAutomationTextPattern,
                IUIAutomationTogglePattern, IUIAutomationValuePattern, ToggleState_On,
                TreeScope_Children, TreeScope_Descendants, UIA_ControlTypePropertyId,
                UIA_E_ELEMENTNOTAVAILABLE, UIA_ExpandCollapseExpandCollapseStatePropertyId,
                UIA_ExpandCollapsePatternId, UIA_HasKeyboardFocusPropertyId, UIA_InvokePatternId,
                UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId,
                UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId,
                UIA_LocalizedControlTypePropertyId, UIA_NamePropertyId, UIA_PATTERN_ID,
                UIA_RadioButtonControlTypeId, UIA_RangeValuePatternId, UIA_RuntimeIdPropertyId,
                UIA_SelectionItemIsSelectedPropertyId, UIA_SelectionItemPatternId,
                UIA_TextPatternId, UIA_TogglePatternId, UIA_ToggleToggleStatePropertyId,
                UIA_ValuePatternId,
            },
            WindowsAndMessaging::IsWindow,
        },
    },
    core::Interface,
};

/// For one call to one app, in milliseconds.
const CALL_TIMEOUT: u32 = 1000;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_CONTROLS: usize = 2000;
const MAX_TEXT: usize = 2000;

const PRESS: &str = "Press";
const TOGGLE: &str = "Toggle";
const EXPAND: &str = "Expand";
const COLLAPSE: &str = "Collapse";
const SELECT: &str = "Select";
const SET_FOCUS: &str = "SetFocus";

type Work = Box<dyn FnOnce(&mut Automation) + Send>;

/// Hands requests to a thread of its own, because UI Automation can block for
/// as long as an app does not answer.
pub struct Accessibility {
    work: mpsc::Sender<Work>,
}

impl Accessibility {
    /// The thread ends by itself after this is dropped.
    pub fn start() -> Result<Self> {
        let (work, requests) = mpsc::channel::<Work>();
        let (opened, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("handfast-controls".into())
            .spawn(move || {
                let _com = match Com::start() {
                    Ok(com) => com,
                    Err(error) => {
                        let _ = opened.send(Err(error));
                        return;
                    }
                };
                // Dropped before `_com`, as its objects need COM.
                let mut automation = match Automation::new() {
                    Ok(automation) => automation,
                    Err(error) => {
                        let _ = opened.send(Err(error));
                        return;
                    }
                };
                let _ = opened.send(Ok(()));
                for work in requests {
                    work(&mut automation);
                }
            })
            .map_err(|error| system("could not start the accessibility thread", error))?;
        result
            .recv()
            .map_err(|_| Error::SessionClosed)?
            .map_err(|error| system("could not reach the accessibility service", error))?;
        Ok(Self { work })
    }

    pub fn controls(&self, window: HWND) -> Result<Controls> {
        // Window handles are numbers that any thread may use.
        let window = window.0 as isize;
        self.run(move |automation| automation.controls(window))
    }

    pub fn invoke(&self, control: &str, action: &str) -> Result<()> {
        let (control, action) = (control.to_owned(), action.to_owned());
        self.run(move |automation| automation.invoke(&control, &action))
    }

    fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Automation) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        let (done, result) = mpsc::channel();
        let work: Work = Box::new(move |automation| {
            // An action must not happen long after its caller gave up.
            if Instant::now() < deadline {
                let _ = done.send(work(automation));
            }
        });
        self.work.send(work).map_err(|_| Error::SessionClosed)?;
        result.recv_timeout(REQUEST_TIMEOUT).map_err(|_| {
            system(
                "the accessibility service did not answer in time",
                "an action may or may not have happened",
            )
        })?
    }
}

struct Com;

impl Com {
    fn start() -> windows::core::Result<Self> {
        // SAFETY: the first use of COM on this thread. `Drop` undoes it.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: matches the successful call in `start`, on the same thread.
        unsafe { CoUninitialize() };
    }
}

struct Automation {
    /// What to fetch along with each control, to save calls to the app.
    details: IUIAutomationCacheRequest,
    filter: IUIAutomationCondition,
    /// Matches password boxes.
    password: IUIAutomationCondition,
    client: IUIAutomation2,
    /// The controls from the last reading of each window, by id.
    known: HashMap<isize, HashMap<String, IUIAutomationElement>>,
}

/// A control, its id, and whether nothing about it is left out.
struct Described {
    control: Control,
    whole: bool,
}

// SAFETY for all blocks in this implementation: they are calls on COM objects
// that this thread created and that are counted references, so they are valid.
// Everything passed in is a constant, a local variable or another such object.
impl Automation {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: see above. COM was started on this thread.
        unsafe {
            let client: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            client.SetConnectionTimeout(CALL_TIMEOUT)?;
            client.SetTransactionTimeout(CALL_TIMEOUT)?;
            // Otherwise an action could pull its window to the front.
            client.SetAutoSetFocus(false)?;
            let details = client.CreateCacheRequest()?;
            // Values are not on this list, because they could be passwords.
            for property in [
                UIA_ControlTypePropertyId,
                UIA_ExpandCollapseExpandCollapseStatePropertyId,
                UIA_HasKeyboardFocusPropertyId,
                UIA_IsEnabledPropertyId,
                UIA_IsKeyboardFocusablePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsPasswordPropertyId,
                UIA_LocalizedControlTypePropertyId,
                UIA_NamePropertyId,
                UIA_RuntimeIdPropertyId,
                UIA_SelectionItemIsSelectedPropertyId,
                UIA_ToggleToggleStatePropertyId,
            ] {
                details.AddProperty(property)?;
            }
            for pattern in [
                UIA_ExpandCollapsePatternId,
                UIA_InvokePatternId,
                UIA_RangeValuePatternId,
                UIA_SelectionItemPatternId,
                UIA_TextPatternId,
                UIA_TogglePatternId,
                UIA_ValuePatternId,
            ] {
                details.AddPattern(pattern)?;
            }
            Ok(Self {
                details,
                filter: client.ControlViewCondition()?,
                password: client
                    .CreatePropertyCondition(UIA_IsPasswordPropertyId, &VARIANT::from(true))?,
                client,
                known: HashMap::new(),
            })
        }
    }

    /// Reads the visible controls of a window in the order the app gives them.
    fn controls(&mut self, window: isize) -> Result<Controls> {
        // SAFETY: a closed window only gives a wrong answer.
        self.known
            .retain(|window, _| unsafe { IsWindow(Some(handle(*window))) }.as_bool());
        // SAFETY: see above.
        let top = unsafe {
            self.client
                .ElementFromHandleBuildCache(handle(window), &self.details)
        }
        .map_err(|error| system("could not read the controls of that window", error))?;
        let deadline = Instant::now() + READ_TIMEOUT;
        let mut known = HashMap::new();
        let mut controls = Controls {
            items: Vec::new(),
            complete: true,
        };
        let mut waiting = vec![(top, 0)];
        while let Some((element, depth)) = waiting.pop() {
            if controls.items.len() == MAX_CONTROLS || Instant::now() > deadline {
                controls.complete = false;
                break;
            }
            match describe(&element, depth, &self.password) {
                Ok(Some(Described { control, whole })) => {
                    known.insert(control.id.clone(), element.clone());
                    controls.items.push(control);
                    controls.complete &= whole;
                }
                Ok(None) => continue,
                // It closed while being read, or its app is not answering.
                Err(_) => {
                    controls.complete = false;
                    continue;
                }
            }
            match self.children(&element) {
                Ok(children) => {
                    waiting.extend(children.into_iter().rev().map(|child| (child, depth + 1)));
                }
                Err(_) => controls.complete = false,
            }
        }
        self.known.insert(window, known);
        Ok(controls)
    }

    fn children(
        &self,
        element: &IUIAutomationElement,
    ) -> windows::core::Result<Vec<IUIAutomationElement>> {
        // SAFETY: see above.
        unsafe {
            let found = element.FindAllBuildCache(TreeScope_Children, &self.filter, &self.details);
            let found = match found {
                Ok(found) => found,
                // An empty answer is an error without a code.
                Err(error) if error.code().is_ok() => return Ok(Vec::new()),
                Err(error) => return Err(error),
            };
            (0..found.Length()?)
                .map(|index| found.GetElement(index))
                .collect()
        }
    }

    fn invoke(&self, control: &str, action: &str) -> Result<()> {
        let element = self
            .known
            .values()
            .find_map(|controls| controls.get(control))
            .ok_or(Error::Missing("that control"))?;
        // SAFETY: see above.
        let result =
            unsafe {
                match action {
                    PRESS => current::<IUIAutomationInvokePattern>(element, UIA_InvokePatternId)?
                        .Invoke(),
                    TOGGLE => current::<IUIAutomationTogglePattern>(element, UIA_TogglePatternId)?
                        .Toggle(),
                    EXPAND => expandable(element)?.Expand(),
                    COLLAPSE => expandable(element)?.Collapse(),
                    SELECT => {
                        let id = UIA_SelectionItemPatternId;
                        current::<IUIAutomationSelectionItemPattern>(element, id)?.Select()
                    }
                    SET_FOCUS => element.SetFocus(),
                    _ => return Err(Error::Missing("that action for this control")),
                }
            };
        // An app can act and still answer late or not at all, for example while
        // it shows a dialog. Trying again could do the action twice.
        result.map_err(|error| {
            if is_gone(&error) {
                Error::Missing("that control")
            } else {
                system("the action may or may not have happened", error)
            }
        })
    }
}

fn handle(window: isize) -> HWND {
    HWND(window as *mut _)
}

fn is_gone(error: &windows::core::Error) -> bool {
    error.code().0 as u32 == UIA_E_ELEMENTNOTAVAILABLE
}

fn current<T: Interface>(element: &IUIAutomationElement, pattern: UIA_PATTERN_ID) -> Result<T> {
    // SAFETY: a call on a valid object. `T` is checked by COM.
    unsafe { element.GetCurrentPatternAs(pattern) }.map_err(|error| {
        Error::Missing(if is_gone(&error) {
            "that control"
        } else {
            "that action for this control"
        })
    })
}

fn expandable(element: &IUIAutomationElement) -> Result<IUIAutomationExpandCollapsePattern> {
    current(element, UIA_ExpandCollapsePatternId)
}

/// `None` for a control that is not visible.
fn describe(
    element: &IUIAutomationElement,
    depth: usize,
    passwords: &IUIAutomationCondition,
) -> windows::core::Result<Option<Described>> {
    // SAFETY: only calls on a valid object. `Cached` calls read
    // what was fetched with it.
    unsafe {
        // The window itself was asked for, so it is always described.
        if depth > 0 && element.CachedIsOffscreen()?.as_bool() {
            return Ok(None);
        }
        // Without an answer to this, the control is left out.
        let password = element.CachedIsPassword()?.as_bool();
        let id = runtime_id(element)?;
        let (value, whole) = if password {
            (None, true)
        } else {
            value(element, passwords)
        };
        let has = |pattern| element.GetCachedPattern(pattern).is_ok();
        let toggle: Option<IUIAutomationTogglePattern> =
            element.GetCachedPatternAs(UIA_TogglePatternId).ok();
        let item: Option<IUIAutomationSelectionItemPattern> =
            element.GetCachedPatternAs(UIA_SelectionItemPatternId).ok();
        let expand: Option<IUIAutomationExpandCollapsePattern> =
            element.GetCachedPatternAs(UIA_ExpandCollapsePatternId).ok();
        let radio = element.CachedControlType()? == UIA_RadioButtonControlTypeId;
        let checked = match (&toggle, &item) {
            (Some(toggle), _) => Some(toggle.CachedToggleState()? == ToggleState_On),
            (None, Some(item)) if radio => Some(item.CachedIsSelected()?.as_bool()),
            _ => None,
        };
        let expand = match expand.map(|expand| expand.CachedExpandCollapseState()) {
            Some(Ok(state)) if state == ExpandCollapseState_Collapsed => Some(EXPAND),
            Some(Ok(state)) if state != ExpandCollapseState_LeafNode => Some(COLLAPSE),
            _ => None,
        };
        let focusable = element.CachedIsKeyboardFocusable()?.as_bool();
        let actions = [
            has(UIA_InvokePatternId).then_some(PRESS),
            toggle.is_some().then_some(TOGGLE),
            expand,
            item.is_some().then_some(SELECT),
            focusable.then_some(SET_FOCUS),
        ];
        let control = Control {
            id,
            depth,
            role: if password {
                "password text".into()
            } else {
                String::from_utf16_lossy(&element.CachedLocalizedControlType()?)
            },
            name: String::from_utf16_lossy(&element.CachedName()?),
            value,
            enabled: element.CachedIsEnabled()?.as_bool(),
            focused: element.CachedHasKeyboardFocus()?.as_bool(),
            checked,
            actions: actions.into_iter().flatten().map(str::to_owned).collect(),
        };
        Ok(Some(Described { control, whole }))
    }
}

/// The text or number in a control, and whether that is all of it. Must not be
/// called for password boxes.
fn value(
    element: &IUIAutomationElement,
    passwords: &IUIAutomationCondition,
) -> (Option<String>, bool) {
    // SAFETY: only calls on a valid object.
    unsafe {
        // Long documents can be read in part only through this one.
        if let Ok(text) = element.GetCachedPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
        {
            // The text of a page can include that of the boxes in it.
            match element.FindFirst(TreeScope_Descendants, passwords) {
                // Nothing found is an error without a code.
                Err(error) if error.code().is_ok() => {}
                _ => return (None, false),
            }
            let text = text
                .DocumentRange()
                .and_then(|range| range.GetText(MAX_TEXT as i32 + 1));
            if let Ok(text) = text {
                let (text, whole) = shorten(&text);
                return (Some(text), whole);
            }
        }
        if let Ok(range) =
            element.GetCachedPatternAs::<IUIAutomationRangeValuePattern>(UIA_RangeValuePatternId)
        {
            let value = range.CurrentValue().map(|value| value.to_string()).ok();
            let whole = value.is_some();
            return (value, whole);
        }
        match element.GetCachedPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
            Ok(value) => match value.CurrentValue() {
                Ok(text) => {
                    let (text, whole) = shorten(&text);
                    (Some(text), whole)
                }
                Err(_) => (None, false),
            },
            Err(_) => (None, !element.GetCachedPattern(UIA_TextPatternId).is_ok()),
        }
    }
}

/// Up to `MAX_TEXT` UTF-16 units, and whether that is all of them.
fn shorten(text: &[u16]) -> (String, bool) {
    let mut end = text.len().min(MAX_TEXT);
    // Do not cut a character in half.
    if end < text.len() && (0xdc00..0xe000).contains(&text[end]) {
        end -= 1;
    }
    (String::from_utf16_lossy(&text[..end]), end == text.len())
}

/// Windows gives every control a list of numbers that no other open control has.
fn runtime_id(element: &IUIAutomationElement) -> windows::core::Result<String> {
    struct Numbers(*mut SAFEARRAY);
    impl Drop for Numbers {
        fn drop(&mut self) {
            // SAFETY: the array was given to the caller, who must free it.
            let _ = unsafe { SafeArrayDestroy(self.0) };
        }
    }
    // SAFETY: a call on a valid object.
    let numbers = Numbers(unsafe { element.GetRuntimeId() }?);
    // SAFETY: the array is valid until `numbers` is dropped, and a null one only
    // fails. It holds 32-bit numbers, so each fits in `number`.
    unsafe {
        let range = SafeArrayGetLBound(numbers.0, 1)?..=SafeArrayGetUBound(numbers.0, 1)?;
        let mut parts = Vec::new();
        for index in range {
            let mut number = 0i32;
            SafeArrayGetElement(numbers.0, &index, (&raw mut number).cast())?;
            parts.push(format!("{number:x}"));
        }
        if parts.is_empty() {
            return Err(windows::core::Error::empty());
        }
        Ok(parts.join("."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_between_characters() {
        let utf16 = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        assert_eq!(shorten(&utf16("a🙂")), ("a🙂".into(), true));
        let long = "a".repeat(MAX_TEXT - 1) + "🙂";
        assert_eq!(shorten(&utf16(&long)), ("a".repeat(MAX_TEXT - 1), false));
    }
}
