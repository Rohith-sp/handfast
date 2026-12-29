//! Calls to the accessibility interface that windows and controls share.

use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFNumber, CFRetained, CFString, CFType, CGPoint, CGSize, ConcreteType,
};
use std::ptr::NonNull;

/// For one call to one app, in seconds.
const CALL_TIMEOUT: f32 = 1.0;

pub type Outcome<T> = std::result::Result<T, AXError>;

/// Something in an app: the app itself, a window or a control.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Element(CFRetained<AXUIElement>);

fn check(error: AXError) -> Outcome<()> {
    if error == AXError::Success {
        Ok(())
    } else {
        Err(error)
    }
}

pub fn name(error: AXError) -> String {
    match error {
        AXError::CannotComplete => "the app did not answer in time".into(),
        AXError::APIDisabled => "accessibility access was not granted".into(),
        AXError(code) => format!("accessibility error {code}"),
    }
}

impl Element {
    pub fn app(pid: i32) -> Self {
        // SAFETY: any number is allowed. A wrong one makes later calls fail.
        let app = unsafe { AXUIElement::new_application(pid) };
        // SAFETY: a call on a valid object. Failing only leaves the default.
        let _ = unsafe { app.set_messaging_timeout(CALL_TIMEOUT) };
        Self(app)
    }

    pub fn everything() -> Self {
        // SAFETY: no input.
        Self(unsafe { AXUIElement::new_system_wide() })
    }

    pub fn get(&self, attribute: &str) -> Outcome<CFRetained<CFType>> {
        let mut value: *const CFType = std::ptr::null();
        // SAFETY: the pointer is to a local variable.
        check(unsafe {
            self.0
                .copy_attribute_value(&CFString::from_str(attribute), NonNull::from(&mut value))
        })?;
        let value = NonNull::new(value.cast_mut()).ok_or(AXError::NoValue)?;
        // SAFETY: after success this is an object that the caller must release.
        Ok(unsafe { CFRetained::from_raw(value) })
    }

    fn get_as<T: ConcreteType>(&self, attribute: &str) -> Outcome<CFRetained<T>> {
        let value = self.get(attribute)?;
        value.downcast().map_err(|_| AXError::NoValue)
    }

    pub fn text(&self, attribute: &str) -> Outcome<String> {
        Ok(self.get_as::<CFString>(attribute)?.to_string())
    }

    pub fn flag(&self, attribute: &str) -> Outcome<bool> {
        Ok(self.get_as::<CFBoolean>(attribute)?.as_bool())
    }

    pub fn element(&self, attribute: &str) -> Outcome<Self> {
        self.get_as(attribute).map(Self)
    }

    /// An empty list if the app says that there is no value.
    pub fn elements(&self, attribute: &str) -> Outcome<Vec<Self>> {
        let list = match self.get_as::<CFArray>(attribute) {
            Err(AXError::NoValue | AXError::AttributeUnsupported) => return Ok(Vec::new()),
            list => list?,
        };
        // SAFETY: arrays from this interface hold objects.
        let list = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(list) };
        let elements = list.iter().filter_map(|item| item.downcast().ok());
        Ok(elements.map(Self).collect())
    }

    pub fn point(&self) -> Outcome<CGPoint> {
        let value = self.get_as::<AXValue>("AXPosition")?;
        let mut point = CGPoint::default();
        // SAFETY: the pointer is to a variable of the type that is asked for.
        // Another type inside the value only makes this fail.
        let read = unsafe { value.value(AXValueType::CGPoint, NonNull::from(&mut point).cast()) };
        read.then_some(point).ok_or(AXError::NoValue)
    }

    pub fn size(&self) -> Outcome<CGSize> {
        let value = self.get_as::<AXValue>("AXSize")?;
        let mut size = CGSize::default();
        // SAFETY: as in `point`.
        let read = unsafe { value.value(AXValueType::CGSize, NonNull::from(&mut size).cast()) };
        read.then_some(size).ok_or(AXError::NoValue)
    }

    pub fn set(&self, attribute: &str, value: &CFType) -> Outcome<()> {
        // SAFETY: a call on valid objects. Apps refuse values of a wrong type.
        check(unsafe {
            self.0
                .set_attribute_value(&CFString::from_str(attribute), value)
        })
    }

    pub fn set_flag(&self, attribute: &str, value: bool) -> Outcome<()> {
        self.set(attribute, CFBoolean::new(value).as_ref())
    }

    pub fn set_point(&self, mut point: CGPoint) -> Outcome<()> {
        // SAFETY: the pointer is to a variable of the type that is named.
        let value = unsafe { AXValue::new(AXValueType::CGPoint, NonNull::from(&mut point).cast()) };
        self.set("AXPosition", value.ok_or(AXError::Failure)?.as_ref())
    }

    pub fn set_size(&self, mut size: CGSize) -> Outcome<()> {
        // SAFETY: the pointer is to a variable of the type that is named.
        let value = unsafe { AXValue::new(AXValueType::CGSize, NonNull::from(&mut size).cast()) };
        self.set("AXSize", value.ok_or(AXError::Failure)?.as_ref())
    }

    pub fn can_set(&self, attribute: &str) -> bool {
        let mut settable = 0;
        // SAFETY: the pointer is to a local variable.
        let asked = check(unsafe {
            self.0
                .is_attribute_settable(&CFString::from_str(attribute), NonNull::from(&mut settable))
        });
        asked.is_ok() && settable != 0
    }

    pub fn actions(&self) -> Outcome<Vec<String>> {
        let mut names: *const CFArray = std::ptr::null();
        // SAFETY: the pointer is to a local variable.
        check(unsafe { self.0.copy_action_names(NonNull::from(&mut names)) })?;
        let names = NonNull::new(names.cast_mut()).ok_or(AXError::NoValue)?;
        // SAFETY: after success this is an array of strings that the caller must
        // release.
        let names = unsafe { CFRetained::from_raw(names.cast::<CFArray<CFString>>()) };
        Ok(names.iter().map(|name| name.to_string()).collect())
    }

    pub fn perform(&self, action: &str) -> Outcome<()> {
        // SAFETY: a call on valid objects.
        check(unsafe { self.0.perform_action(&CFString::from_str(action)) })
    }

    pub fn pid(&self) -> Outcome<i32> {
        let mut pid = 0;
        // SAFETY: the pointer is to a local variable.
        check(unsafe { self.0.pid(NonNull::from(&mut pid)) })?;
        Ok(pid)
    }

    /// The number of a window, as in the window server's list.
    pub fn window_number(&self) -> Outcome<u32> {
        // Not in Apple's documentation, but there is no public way to tell apart
        // two windows with the same title. Window managers depend on it.
        unsafe extern "C-unwind" {
            fn _AXUIElementGetWindow(element: &AXUIElement, number: *mut u32) -> AXError;
        }
        let mut number = 0;
        // SAFETY: the element is valid and the pointer is to a local variable.
        check(unsafe { _AXUIElementGetWindow(&self.0, &mut number) })?;
        Ok(number)
    }
}

/// Text or a number as text, and a number by itself.
pub fn plain(value: &CFRetained<CFType>) -> (Option<String>, Option<f64>) {
    let value: &CFType = value;
    if let Some(text) = value.downcast_ref::<CFString>() {
        (Some(text.to_string()), None)
    } else if let Some(number) = value.downcast_ref::<CFNumber>() {
        let number = number.as_f64();
        (number.map(|number| number.to_string()), number)
    } else if let Some(flag) = value.downcast_ref::<CFBoolean>() {
        (None, Some(f64::from(u8::from(flag.as_bool()))))
    } else {
        (None, None)
    }
}
