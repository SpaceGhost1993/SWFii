use crate::avm2::Error;
use crate::avm2::Value;
use crate::avm2::activation::Activation;
use crate::avm2::function::FunctionArgs;
use crate::avm2::parameters::ParametersExt;

pub fn upload_from_byte_array<'gc>(
    activation: &mut Activation<'_, 'gc>,
    this: Value<'gc>,
    args: FunctionArgs<'_, 'gc>,
) -> Result<Value<'gc>, Error<'gc>> {
    let this = this.as_object().unwrap();

    if let Some(vertex_buffer) = this.as_vertex_buffer() {
        let byte_array = args.get_object(activation, 0, "data")?;

        let byte_array = byte_array
            .as_bytearray()
            .expect("Parameter must be a ByteArray");

        let byte_offset = args.get_u32(1);
        let start_vertex = args.get_u32(2);
        let num_vertices = args.get_u32(3);

        let data = byte_array
            .read_at(
                num_vertices as usize * 4 * vertex_buffer.data32_per_vertex() as usize,
                byte_offset as usize,
            )
            .map_err(|e| e.to_avm(activation))?;

        vertex_buffer.context3d().upload_vertex_buffer_data(
            vertex_buffer,
            data,
            start_vertex as usize,
            vertex_buffer.data32_per_vertex(),
        );
    }
    Ok(Value::Undefined)
}

pub fn upload_from_vector<'gc>(
    activation: &mut Activation<'_, 'gc>,
    this: Value<'gc>,
    args: FunctionArgs<'_, 'gc>,
) -> Result<Value<'gc>, Error<'gc>> {
    let this = this.as_object().unwrap();

    if let Some(vertex_buffer) = this.as_vertex_buffer() {
        let vector = args.get_object(activation, 0, "data")?;

        let vector = vector
            .as_vector_storage()
            .expect("Parameter must be a Vector");

        let start_vertex = args.get_u32(1);
        let num_vertices = args.get_u32(2);

        let n = num_vertices as usize * vertex_buffer.data32_per_vertex() as usize;

        // WiiFlash Mission 118: little-endian bytes, as uploadFromByteArray gives and the backends read (the native-order
        // cast was big-endian on the Wii; unchanged on little-endian hosts)
        // WiiFlash Mission 130 (D4): written straight into one reused buffer (was a float list, then a byte list grown
        // by repeated reallocation, on every upload); a buffer above 256 KiB is not kept
        // (a plain static, C1b: a thread_local costs two system calls per access on the Wii)
        // (Mission 155.1: the static is in wiiflash_m155.rs, which frees it at the end of the game)
        use crate::wiiflash_m155::M130_UPLOAD;
        {
            let b = &M130_UPLOAD.0;
            let mut data_bytes = std::mem::take(&mut *b.borrow_mut());
            data_bytes.clear();
            data_bytes.reserve_exact(n.min(vector.length()) * 4);
            for val in vector.iter().take(n) {
                data_bytes.extend_from_slice(&(val.as_f64() as f32).to_le_bytes());
            }

            vertex_buffer.context3d().upload_vertex_buffer_data(
                vertex_buffer,
                &data_bytes,
                start_vertex as usize,
                vertex_buffer.data32_per_vertex(),
            );
            if data_bytes.capacity() <= 256 * 1024 {
                *b.borrow_mut() = data_bytes;
            }
        }
    }
    Ok(Value::Undefined)
}
