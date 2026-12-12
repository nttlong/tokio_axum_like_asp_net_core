use std::collections::BTreeMap;
use std::sync::Mutex;
use unvs::web::prelude::*;

#[dto(input)]
pub struct ProductInput {
    pub name: String,
    pub price: f64,
}

#[dto(output)]
#[derive(Clone)]
pub struct Product {
    pub id: u64,
    pub name: String,
    pub price: f64,
}

#[injectable]
pub struct ProductStore {
    #[no_inject]
    products: Mutex<BTreeMap<u64, Product>>,
}

impl ProductStore {
    fn save(&self, id: Option<u64>, input: ProductInput) -> Product {
        let mut products = self.products.lock().unwrap();
        let id = id.unwrap_or_else(|| products.keys().last().map_or(1, |last| last + 1));
        let product = Product {
            id,
            name: input.name,
            price: input.price,
        };
        products.insert(id, product.clone());
        product
    }
}

#[controller("/api/products")]
pub struct ProductController {
    store: Arc<ProductStore>,
}

#[routes]
impl ProductController {
    #[route(path = "/", methods = [GET])]
    pub async fn list(&self) -> Vec<Product> {
        self.store
            .products
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    #[route(path = "/{id}", methods = [GET])]
    pub async fn get(&self, id: u64) -> Result<Product, AppError> {
        let products = self.store.products.lock().unwrap();
        products
            .get(&id)
            .cloned()
            .ok_or_else(|| AppError::not_found(format!("Product {id} does not exist.")))
    }

    #[route(path = "/", methods = [POST])]
    pub async fn create(&self, input: ProductInput) -> Result<Created<Product>, AppError> {
        if input.name.trim().is_empty() {
            let mut errors = ValidationErrors::new();
            errors.add("name", "Name is required.");
            return Err(AppError::validation(errors));
        }
        Ok(Created(self.store.save(None, input)))
    }

    #[route(path = "/{id}", methods = [PUT])]
    pub async fn update(&self, id: u64, input: ProductInput) -> Result<Product, AppError> {
        self.get(id).await?;
        Ok(self.store.save(Some(id), input))
    }

    #[route(path = "/{id}", methods = [DELETE])]
    pub async fn delete(&self, id: u64) -> Result<(), AppError> {
        match self.store.products.lock().unwrap().remove(&id) {
            Some(_) => Ok(()),
            None => Err(AppError::not_found(format!("Product {id} does not exist."))),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut server = Server::new("0.0.0.0", 8080);
    provide!(server, ProductStore);
    server.add_controller::<ProductController>();
    server.run_async().await?;
    Ok(())
}
