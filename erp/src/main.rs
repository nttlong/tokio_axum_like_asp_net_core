//use std::clone;

use std::clone;


struct MyStruct<T:Clone> {
    field1: i32,
    field2: T,
}
impl<T:Clone> MyStruct<T> {
    fn code(&self) -> T {
        self.field2.clone()
    }
    fn set_code(&mut self, new_code: T) {
        self.field2 = new_code;
    }
}

fn test( s : &mut MyStruct<String>)->String {
    s.set_code("New code".to_string());
    s.code()
    
}
fn main() {
    println!("Hello, world!");
    let mut my_struct = MyStruct { field1: 5, field2: "Hello, world!".into() };
    let code = test(&mut my_struct);
    println!("{code}");
}
