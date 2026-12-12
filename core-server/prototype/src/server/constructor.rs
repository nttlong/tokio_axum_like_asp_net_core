use super::types::Server;

impl Server {
    pub fn new(binding: String, port: u16) -> Self {
        Self { binding, port }
    }

}
