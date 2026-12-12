use super::types::Server;
impl Server {
    

    pub fn start(&self) {
        println!("Starting server on {}:{}...", self.binding, self.port);
    }
}