use std::any::{Any, TypeId, type_name};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

type Services = HashMap<TypeId, Box<dyn Any + Send + Sync>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerError {
    Duplicate { type_name: &'static str },
    NotRegistered { type_name: &'static str },
    TypeMismatch { type_name: &'static str },
}

impl fmt::Display for ContainerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Duplicate { type_name } => {
                write!(f, "`{type_name}` is already registered in this scope")
            }
            Self::NotRegistered { type_name } => write!(f, "`{type_name}` is not registered"),
            Self::TypeMismatch { type_name } => {
                write!(f, "registration for `{type_name}` has a different type")
            }
        }
    }
}

impl std::error::Error for ContainerError {}

#[derive(Default)]
pub struct ContainerBuilder {
    services: Services,
    parent: Option<Container>,
}

impl ContainerBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<T: ?Sized + Send + Sync + 'static>(
        &mut self,
        value: Arc<T>,
    ) -> Result<&mut Self, ContainerError> {
        let key = TypeId::of::<Arc<T>>();
        if self.services.contains_key(&key) {
            return Err(ContainerError::Duplicate {
                type_name: type_name::<T>(),
            });
        }
        self.services.insert(key, Box::new(value));
        Ok(self)
    }

    pub fn contains<T: ?Sized + 'static>(&self) -> bool {
        self.services.contains_key(&TypeId::of::<Arc<T>>())
    }

    pub fn build(self) -> Container {
        Container {
            services: Arc::new(self.services),
            parent: self.parent.map(Arc::new),
        }
    }
}

#[derive(Clone)]
pub struct Container {
    services: Arc<Services>,
    parent: Option<Arc<Container>>,
}

impl Container {
    pub fn builder() -> ContainerBuilder {
        ContainerBuilder::new()
    }

    pub fn resolve<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>, ContainerError> {
        if let Some(value) = self.services.get(&TypeId::of::<Arc<T>>()) {
            return value
                .downcast_ref::<Arc<T>>()
                .cloned()
                .ok_or(ContainerError::TypeMismatch {
                    type_name: type_name::<T>(),
                });
        }
        match &self.parent {
            Some(parent) => parent.resolve::<T>(),
            None => Err(ContainerError::NotRegistered {
                type_name: type_name::<T>(),
            }),
        }
    }

    pub fn contains<T: ?Sized + 'static>(&self) -> bool {
        self.services.contains_key(&TypeId::of::<Arc<T>>())
            || self
                .parent
                .as_ref()
                .is_some_and(|parent| parent.contains::<T>())
    }

    pub fn scope(&self) -> ContainerBuilder {
        ContainerBuilder {
            services: HashMap::new(),
            parent: Some(self.clone()),
        }
    }
}
