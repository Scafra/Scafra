//! Settings that follow the configuration while the application runs.

use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError, RwLock},
};

use serde::{de::DeserializeOwned, Serialize};

use crate::{ConfigError, ConfigLoader, ConfigProperties};

type Follower<T> = Box<dyn Fn(&T) + Send + Sync>;

/// Settings that can change while the application runs.
///
/// Use it as a field or argument in place of `Settings<PaymentSettings>`, and
/// ask for the values each time they are needed:
///
/// ```ignore
/// #[service]
/// pub struct Payments {
///     settings: LiveSettings<PaymentSettings>,
/// }
///
/// let limit = self.settings.now().limit;
/// ```
///
/// The files are read again every `configuration.reload_seconds`, or when an
/// operator asks for it at `/actuator/configuration/reload`. A value that is not
/// valid is refused together with everything else that was changed, and the
/// application goes on with the old one.
pub struct LiveSettings<T>(Arc<State<T>>);

struct State<T> {
    current: RwLock<Current<T>>,
    followers: Mutex<Vec<Follower<T>>>,
}

struct Current<T> {
    value: Arc<T>,
    /// As it is written in the configuration. A secret is left out when a value
    /// is written again, so values cannot be compared.
    written: serde_yaml::Value,
}

impl<T> Clone for LiveSettings<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: fmt::Debug> fmt::Debug for LiveSettings<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("LiveSettings")
            .field(&self.now())
            .finish()
    }
}

impl<T: Default> Default for LiveSettings<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> LiveSettings<T> {
    /// Wraps a value, normally in a test.
    pub fn new(value: T) -> Self {
        Self::with(value, serde_yaml::Value::Null)
    }

    fn with(value: T, written: serde_yaml::Value) -> Self {
        Self(Arc::new(State {
            current: RwLock::new(Current {
                value: Arc::new(value),
                written,
            }),
            followers: Mutex::default(),
        }))
    }

    /// The values that apply now. Keep the result for one piece of work, so
    /// that all of it sees the same values.
    pub fn now(&self) -> Arc<T> {
        let current = self.0.current.read();
        Arc::clone(&current.unwrap_or_else(PoisonError::into_inner).value)
    }

    /// Calls `follower` with the new values after each change. It must not
    /// wait, and it must not add followers to the same settings.
    pub fn on_change(&self, follower: impl Fn(&T) + Send + Sync + 'static) {
        let mut followers = self
            .0
            .followers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        followers.push(Box::new(follower));
    }

    /// Gives everybody who has these settings a new value, normally in a test.
    pub fn set(&self, value: T) {
        self.replace(value, serde_yaml::Value::Null);
    }

    fn replace(&self, value: T, written: serde_yaml::Value) {
        let value = Arc::new(value);
        *self
            .0
            .current
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Current {
            value: Arc::clone(&value),
            written,
        };
        let followers = self
            .0
            .followers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for follower in followers.iter() {
            follower(&value);
        }
    }

    /// Reads and checks the values of this loader.
    pub fn load_from(loader: &ConfigLoader) -> Result<Self, ConfigError>
    where
        T: ConfigProperties + DeserializeOwned + Serialize + Default,
        T::Error: fmt::Display,
    {
        let (value, written) = loader.section::<T>()?;
        Ok(Self::with(value, written))
    }
}

/// Puts a value that has been checked in place.
#[doc(hidden)]
pub type Apply = Box<dyn FnOnce() + Send>;

impl<T> LiveSettings<T>
where
    T: ConfigProperties + DeserializeOwned + Serialize + Default + Send + Sync + 'static,
    T::Error: fmt::Display,
{
    /// Reads and checks the values again. `None` when they are the same. The
    /// new ones apply when the result is called, so that several settings
    /// change together or not at all.
    #[doc(hidden)]
    pub fn prepare(&self, loader: &ConfigLoader) -> Result<Option<Apply>, ConfigError> {
        let (value, written) = loader.section::<T>()?;
        let is_same = {
            let current = self.0.current.read();
            current.unwrap_or_else(PoisonError::into_inner).written == written
        };
        let live = self.clone();
        Ok((!is_same).then(|| Box::new(move || live.replace(value, written)) as Apply))
    }
}

/// How a section was written when the application read it.
#[doc(hidden)]
pub struct Written(serde_yaml::Value);

impl Written {
    /// The section of `T`, as this loader has it.
    pub fn of<T>(loader: &ConfigLoader) -> Result<(T, Self), ConfigError>
    where
        T: ConfigProperties + DeserializeOwned + Serialize + Default,
        T::Error: fmt::Display,
    {
        let (value, written) = loader.section::<T>()?;
        Ok((value, Self(written)))
    }

    /// Whether the section is valid and says something else now.
    pub fn has_changed<T>(&self, loader: &ConfigLoader) -> Result<bool, ConfigError>
    where
        T: ConfigProperties + DeserializeOwned + Serialize + Default,
        T::Error: fmt::Display,
    {
        Ok(loader.section::<T>()?.1 != self.0)
    }
}
