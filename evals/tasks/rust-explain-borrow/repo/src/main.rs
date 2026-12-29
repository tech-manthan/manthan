fn main() {
    let mut names = vec![String::from("ann"), String::from("bo")];
    let first = &names[0];
    names.push(String::from("cy"));
    println!("{first} and {} more", names.len() - 1);
}
