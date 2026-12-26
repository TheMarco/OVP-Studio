//! Native detached window for systems without CAMetalLayer. Keep the surface
//! and last completed frame on the event thread for expose and resize events.
use softbuffer::{Context, Surface};
use std::{cell::RefCell, num::NonZeroU32, sync::mpsc, time::Duration};
use tauri::{AppHandle, Manager, Window, WindowEvent, window::WindowBuilder};

const LABEL: &str = "ovp-native-monitor";
struct Monitor {
    surface: Surface<Window, Window>,
    last: Option<(u32, u32, Vec<u8>)>,
}
thread_local! {static VIEW: RefCell<Option<Monitor>> = const { RefCell::new(None) };}

fn error(e: impl std::fmt::Display) -> String {e.to_string()}
impl Monitor {
    fn draw(&mut self)->Result<(), String>{
        let Some((w,h,rgba))=&self.last else {return Ok(())};
        let size=self.surface.window().inner_size().map_err(error)?;
        let (Some(width),Some(height))=(NonZeroU32::new(size.width),NonZeroU32::new(size.height)) else {return Ok(())};
        self.surface.resize(width,height).map_err(error)?;
        let mut target=self.surface.buffer_mut().map_err(error)?;
        let scale=(size.width as f64 / *w as f64).min(size.height as f64 / *h as f64);
        let dw=((*w as f64*scale).round() as usize).clamp(1,size.width as usize);
        let dh=((*h as f64*scale).round() as usize).clamp(1,size.height as usize);
        let left=(size.width as usize-dw)/2;
        let top=(size.height as usize-dh)/2;
        target.fill(0);
        for y in 0..dh {
            let row=(y+top)*size.width as usize+left;
            let sy=y*(*h as usize)/dh;
            for x in 0..dw {
                let pos=4*(sy*(*w as usize)+x*(*w as usize)/dw);
                target[row+x]=u32::from_be_bytes([0,rgba[pos],rgba[pos+1],rgba[pos+2]]);
            }
        }
        target.present().map_err(error)
    }
}

// Never enqueue another frame before the current presentation completes.
fn on_ui(app:&AppHandle, work:impl FnOnce()->Result<(),String>+Send+'static)->Result<(),String>{
    let (tx,rx)=mpsc::sync_channel(1);
    app.run_on_main_thread(move||{let _=tx.send(work());}).map_err(error)?;
    rx.recv_timeout(Duration::from_secs(3)).map_err(error)?
}

pub fn attach(app:&AppHandle)->Result<(),String>{
    if let Some(window)=app.get_window(LABEL){ return window.show().map_err(error); }
    let window=WindowBuilder::new(app,LABEL).title("OVP Studio · Program Monitor")
        .inner_size(960.0,540.0).visible(false).build().map_err(error)?;
    window.on_window_event(move |event|match event {
        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged{..} => VIEW.with(|v| {
            if let Ok(mut slot)=v.try_borrow_mut(){
                if let Some(view)=slot.as_mut(){let _=view.draw();}
            }
        }),
        WindowEvent::Destroyed => VIEW.with(|v|{v.borrow_mut().take();}),
        _=>{}
    });
    let handle=window.clone();
    if let Err(e)=on_ui(app,move||{
        let context=Context::new(handle.clone()).map_err(error)?;
        let surface=Surface::new(&context,handle).map_err(error)?;
        VIEW.with(|v| v.replace(Some(Monitor{surface,last:None})));
        Ok(())
    }){let _=window.destroy();return Err(e);}
    window.show().map_err(error)
}
pub fn detach(app:&AppHandle){
    if let Some(window)=app.get_window(LABEL){let _=window.destroy();}
}
pub fn present(app:&AppHandle,w:u32,h:u32,rgba:Vec<u8>)->Result<(),String>{
    if w==0 || h==0 || rgba.len()!=w as usize*h as usize*4{return Err("Invalid monitor frame".into());}
    on_ui(app,move||VIEW.with(|v|{
        let mut slot=v.borrow_mut();
        let view=slot.as_mut().ok_or("Native monitor is closed")?;
        view.last=Some((w,h,rgba));
        view.draw()
    }))
}
