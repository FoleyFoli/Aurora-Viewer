 // This main-body extension uses the same fixture hull sections for the physical
 // collector and the visible runabout. Both archived and candidate collectors
 // receive the same 60 Hz course, roll, sections, and 15 Hz capture.
 let sections: Vec<[f32;4]>=std::fs::read_to_string(
     std::env::var("WATER_REPLAY_STATIONS").unwrap()).unwrap().lines().map(|row|{
     let a:Vec<f32>=row.split(',').map(|x|x.parse().unwrap()).collect();
     a.try_into().unwrap()
 }).collect();
 let mut broad_modes=modes(0);
 broad_modes.retain(|m|m.data[2]>0.0);
 broad_modes.sort_by(|a,b|b.data[2].total_cmp(&a.data[2])); broad_modes.truncate(384);
 // The render fixture enables the deep-water broad band at gain 3, family
 // amplitude 2, rotation zero, neutral spread 0.5, scale and chop 1.
 // Evaluate the same dominant-coefficient CPU approximation as the viewer.
 let broad=|p:Vec2,time:f32|{
     let mut xy=Vec2::ZERO; let mut height=0.0;
     for m in &broad_modes {
         let [kx,ky,amp,phase]=m.data; let k=Vec2::new(kx,ky);
         let w=mixed_weight(0.5,m.transition_start);
         for (dir,share) in [(k,1.0-w),(m.mixed,w)] {
             if share==0.0 {continue;}
             let angle=dir.dot(p)-(9.81*k.length()).sqrt()*time+phase;
             xy-=dir.normalize()*angle.sin()*amp*2.0*share*0.65;
             height+=angle.cos()*amp*2.0*share*3.0;
         }
     }
     xy.extend(height)
 };
 let z_world=|p:Vec2,t:f32|broad(p-broad(p,t).truncate(),t).z;
 for mph in [7,21] {
     let file=|role:&str|std::fs::File::create(format!("{dir}/{role}-{mph}.bin")).unwrap();
     let mut poses=file("poses"); let mut out=file("events"); let mut roll=file("heel");
     let mut boats=hulls::Hulls::default(); let mut history=Vec::new();
     for tick in 0..=1680 {
         let t=tick as f32/60.0; let p=chart::reference_pose(t,mph as f32);
         let heel=chart::contact_heel(p);
         let root=p.center.extend(20.0);
         let rot=Quat::from_rotation_z(p.heading)*Quat::from_rotation_x(heel);
         let mut hull=hulls::Hull::new(root,rot,20.0);
         for pair in sections.windows(2) {
             let [a,b]=[pair[0],pair[1]];
             let keel=(a[2]+b[2])*0.5; let deck=(a[3]+b[3])*0.5;
             let center=Vec3::new(0.5*(b[0]+a[0]),0.0,0.5*(deck+keel));
             let half=Vec3::new(0.5*(b[0]-a[0]),0.5*(a[1]+b[1]),0.5*(deck-keel));
             hull.add_part(root+rot*center,rot,half,20.0);
         }
         boats.sample(1,hull,t,&mut history); boats.finish(t,&mut history);
         history.retain(|e|t-e.position[3]<7.0);
         // BEGIN CANDIDATE
         let mut tangent=None;
         boats.update_breakers(t,p.center,80.0,|xy,level|{
             // The displayed boat rides the local swell tangent. Return the wave
             // height relative to that tangent in this waterline-level chart.
             let (z,grad)=*tangent.get_or_insert_with(||{
                 let z=z_world(p.center,t);
                 (z,Vec2::new(z_world(p.center+Vec2::X*0.05,t)-z,
                               z_world(p.center+Vec2::Y*0.05,t)-z)/0.05)
             });
             level+z_world(xy,t)-z-grad.dot(xy-p.center)
         });
         // END CANDIDATE
         if tick%4!=0 {continue;}
         let mut snap=boats.snapshot(&history);
         // BEGIN CANDIDATE
         for mut contact in boats.contacts() {
             // Convert captured launch Z to world space for ballistic rendering.
             // The collector ran in the same co-heaving tangent chart as the hull.
             if contact.params[1]==11.0 {
                 let birth=contact.position[3];
                 let center=chart::reference_pose(birth,mph as f32).center;
                 let z=z_world(center,birth);
                 let grad=Vec2::new(z_world(center+Vec2::X*0.05,birth)-z,
                                    z_world(center+Vec2::Y*0.05,birth)-z)/0.05;
                 contact.position[2]+=z+grad.dot(Vec2::new(contact.position[0],contact.position[1])-center);
             }
             snap.push(contact);
         }
         // END CANDIDATE
         for x in [t,p.center.x,p.center.y,p.heading,p.speed,snap.len() as f32] {
             poses.write_all(&x.to_le_bytes()).unwrap();
         }
         roll.write_all(&heel.to_le_bytes()).unwrap();
         for e in snap {for v in [e.position,e.motion,e.params] {for x in v {
             out.write_all(&x.to_le_bytes()).unwrap();
         }}}
     }
 }
}
