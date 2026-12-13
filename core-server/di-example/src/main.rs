use std::slice::GetDisjointMutError::IndexOutOfBounds;
use  serde::{Deserialize, Serialize };
use  serde_yaml_ng;
trait  TAppConfig<TConfig> {
    //read yaml file config and map to TConfig
    async fn get_config(&self,file_path: &str) -> std::io::Result<TConfig>;
    async fn get_content(&self,file_path: &str) -> std::io::Result<String>;
    
}
#[derive(   Debug,Clone, Serialize, Deserialize)]
struct AppConfigInfo {
    pub  bind: String,
    pub  port: u16,
}

struct AppConfig {
    pub config_info: AppConfigInfo,
}
impl  TAppConfig<AppConfigInfo> for AppConfig {
    async fn get_content(&self,file_path: &str) -> std::io::Result<String> {
        tokio::fs::read_to_string(file_path).await.map_err(|e|{
            if e.kind() == std::io::ErrorKind::NotFound {
                std::io::Error::new(std::io::ErrorKind::NotFound, format!("File {} not found", file_path))  
            } else {
               e
            }
        })
    }
    async fn get_config(&self,file_path: &str) -> std::io::Result<AppConfigInfo> {
        //call get_content to read the file content
        let content = self.get_content(file_path).await?;
        let config_info: AppConfigInfo = serde_yaml_ng::from_str(&content).map_err(|e| {
           /*
             let config_info: AppConfigInfo = serde_yaml_ng::from_str(&content).map_err(|e| {
     |                                          ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ unsatisfied trait bound
            */
           
            std::io::Error::new(std::io::ErrorKind::InvalidData, format!("Failed to parse YAML: {}", e))
        })?;        
        //parse the content into AppConfigInfo
        
        Ok(config_info)
    }
    
}
struct AppContainer {

}

#[tokio::main]
async fn main() {
    let ins=Box::new(AppConfig{
        config_info: AppConfigInfo{
            bind: "127.0.0.1".into(),
            port: 8080,
        }
    });
    let ret= ins.get_config ("config.yaml").await;
    /*
        let txt= ins.get_content("config.yaml").await;
   |                  ^^^^^^^^^^^ method not found in `Box<AppConfig>`
     */
    if ret.is_err() {
        println!("Error: {}",ret.err().unwrap());
        return;
    }
    let config=ret.unwrap();   
    print!("{:?}",config);
}
