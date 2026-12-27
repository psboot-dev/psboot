#[global_allocator]
static HEAP: psboot_rt::Heap = psboot_rt::Heap;

fn main() {
    psboot::screen();
    psboot::autoload();
    psboot::run("psboot", psboot::builtin())
}
