import SwiftUI

/// Original industrial tile: a copper conveyor and a geometric gear, not game art.
struct MindustryTile: View {
    var body: some View {
        GeometryReader { proxy in
            let size = proxy.size.width
            RoundedRectangle(cornerRadius: size * 0.2)
                .fill(Color(red: 0.18, green: 0.23, blue: 0.28))
                .overlay {
                    RoundedRectangle(cornerRadius: size * 0.08)
                        .fill(Color(red: 0.83, green: 0.57, blue: 0.29))
                        .frame(width: size * 0.72, height: size * 0.27)
                        .rotationEffect(.degrees(-35))
                }
                .overlay {
                    Image(systemName: "gearshape.fill")
                        .font(.system(size: size * 0.56, weight: .bold))
                        .foregroundStyle(Color(red: 0.82, green: 0.88, blue: 0.91))
                }
                .padding(size * 0.06)
        }
    }
}
