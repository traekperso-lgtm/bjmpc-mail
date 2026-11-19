// Pas de console noire sous Windows en version finale.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    bjmpc_mail_lib::run()
}
